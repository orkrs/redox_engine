//! The public runtime: owns instances, delegates execution to a backend.

use crate::{
    InstanceId, ScriptCommand, ScriptConfig, ScriptError, ScriptEvent, WorldQueries,
    backend::{BackendInstance, ScriptBackend},
    wasmi_backend::WasmiBackend,
};

struct Slot {
    generation: u32,
    instance: Option<Box<dyn BackendInstance>>,
    disabled: bool,
}

impl Slot {
    fn instance(&self) -> &dyn BackendInstance {
        self.instance
            .as_deref()
            .expect("live slot checked by caller")
    }

    fn instance_mut(&mut self) -> &mut dyn BackendInstance {
        self.instance
            .as_deref_mut()
            .expect("live slot checked by caller")
    }
}

/// The WebAssembly engine behind a [`ScriptRuntime`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BackendKind {
    /// The `wasmi` interpreter (default).
    Wasmi,
    /// The `wasmtime` Cranelift JIT (cargo feature `wasmtime`).
    #[cfg(feature = "wasmtime")]
    Wasmtime,
}

/// Hosts script instances with fuel, memory and permission limits.
pub struct ScriptRuntime {
    config: ScriptConfig,
    backend: Box<dyn ScriptBackend>,
    slots: Vec<Slot>,
    /// Slot indices freed by `remove_instance`, reused by `instantiate`
    /// with a bumped generation (SCRIPT-01).
    free_slots: Vec<u32>,
    /// Total fuel all instances may consume per frame (SCRIPT-03);
    /// `None` = unlimited. Hosts call [`Self::begin_frame`] once per frame.
    frame_fuel_budget: Option<u64>,
    frame_fuel_spent: u64,
}

impl ScriptRuntime {
    /// Creates a runtime on the default (`wasmi`) backend that applies `config` to every instance.
    pub fn new(config: ScriptConfig) -> Self {
        Self {
            config,
            backend: Box::new(WasmiBackend::new()),
            slots: Vec::new(),
            free_slots: Vec::new(),
            frame_fuel_budget: None,
            frame_fuel_spent: 0,
        }
    }

    /// Creates a runtime on an explicitly chosen engine.
    ///
    /// # Errors
    ///
    /// [`ScriptError::Compile`] if the engine cannot be created.
    pub fn with_backend(config: ScriptConfig, kind: BackendKind) -> Result<Self, ScriptError> {
        let backend: Box<dyn ScriptBackend> = match kind {
            BackendKind::Wasmi => Box::new(WasmiBackend::new()),
            #[cfg(feature = "wasmtime")]
            BackendKind::Wasmtime => Box::new(crate::wasmtime_backend::WasmtimeBackend::new()?),
        };
        Ok(Self {
            config,
            backend,
            slots: Vec::new(),
            free_slots: Vec::new(),
            frame_fuel_budget: None,
            frame_fuel_spent: 0,
        })
    }

    /// Compiles, links and instantiates a module. It must export `on_update(f32)`.
    pub fn instantiate(&mut self, wasm: &[u8]) -> Result<InstanceId, ScriptError> {
        let instance = self.backend.instantiate(wasm, &self.config)?;
        let (index, generation) = match self.free_slots.pop() {
            Some(index) => {
                let slot = &mut self.slots[index as usize];
                slot.generation = slot.generation.wrapping_add(1);
                if slot.generation == 0 {
                    slot.generation = 1;
                }
                slot.instance = Some(instance);
                slot.disabled = false;
                (index, slot.generation)
            }
            None => {
                let index = u32::try_from(self.slots.len())
                    .map_err(|_| ScriptError::Link("too many script instances".into()))?;
                self.slots.push(Slot {
                    generation: 1,
                    instance: Some(instance),
                    disabled: false,
                });
                (index, 1)
            }
        };
        Ok(InstanceId {
            index,
            generation,
        })
    }

    /// Frees the instance's storage for reuse by a later
    /// [`Self::instantiate`] (SCRIPT-01). The slot is reused with a bumped
    /// generation, so the removed id — and every other stale copy of it —
    /// stops resolving instead of silently addressing the new occupant.
    /// Returns `false` for unknown or already-removed ids.
    pub fn remove_instance(&mut self, id: InstanceId) -> bool {
        let Some(slot) = self.slot_mut(id) else {
            return false;
        };
        slot.instance = None;
        slot.disabled = false;
        self.free_slots.push(id.index);
        true
    }

    /// Reads `path` from an asset source and instantiates it.
    ///
    /// # Errors
    ///
    /// [`ScriptError::Asset`] if the file cannot be read, otherwise as [`Self::instantiate`].
    pub fn instantiate_from_source(
        &mut self,
        source: &dyn redox_asset::AssetSource,
        path: &str,
    ) -> Result<InstanceId, ScriptError> {
        let bytes = source
            .read(path)
            .map_err(|e| ScriptError::Asset(format!("{path}: {e}")))?;
        self.instantiate(&bytes)
    }

    /// Replaces the module of `id` with `wasm`, keeping the id (F6-03).
    ///
    /// Host-side state migrates to the new module automatically: inputs,
    /// action levels (edges are pulses and do not migrate), outputs, queued
    /// events/commands, buffered logs, the guest clock, and the installed
    /// world queries (the same `Box`, no re-registration call needed). Guest
    /// memory (globals/statics) always starts fresh. The new module is
    /// instantiated first: if it does not compile, link or export
    /// `on_update`, the old module keeps running with everything intact and
    /// the error is returned. A disabled (trapped) instance is enabled
    /// again on success.
    ///
    /// # Errors
    ///
    /// [`ScriptError::Disabled`] for an unknown id; otherwise the errors of [`Self::instantiate`].
    pub fn reload(&mut self, id: InstanceId, wasm: &[u8]) -> Result<(), ScriptError> {
        let inputs = self
            .slot(id)
            .ok_or(ScriptError::Disabled)?
            .instance()
            .inputs();
        let actions = self
            .slot(id)
            .ok_or(ScriptError::Disabled)?
            .instance()
            .actions();
        // Instantiate first: a failed reload must leave the old module —
        // including its queued events and installed world — untouched.
        let mut instance = self.backend.instantiate(wasm, &self.config)?;
        let (outputs, events, commands, logs, clock, world) = {
            let old = self.slot_mut(id).ok_or(ScriptError::Disabled)?.instance_mut();
            (
                old.outputs_snapshot(),
                old.take_events(),
                old.take_commands(),
                old.take_logs(),
                old.clock_seconds(),
                old.take_world_queries(),
            )
        };
        for (name, value) in &inputs {
            instance.set_input(name, *value);
        }
        for (name, value) in &outputs {
            instance.set_output(name, *value);
        }
        for (name, mut state) in actions {
            state.pressed = false;
            state.released = false;
            instance.set_action_state(&name, state);
        }
        instance.restore_events(events);
        instance.restore_commands(commands);
        instance.restore_logs(logs);
        instance.restore_clock(clock);
        if let Some(world) = world {
            instance.set_world_queries(world);
        }
        let slot = self.slot_mut(id).ok_or(ScriptError::Disabled)?;
        slot.instance = Some(instance);
        slot.disabled = false;
        Ok(())
    }

    /// Sets a named input value the script reads with `get_f32`; false for an unknown instance.
    pub fn set_input(&mut self, id: InstanceId, name: &str, value: f32) -> bool {
        match self.slot_mut(id) {
            Some(slot) => {
                slot.instance_mut().set_input(name, value);
                true
            }
            None => false,
        }
    }

    /// Sets many named inputs at once, as [`Self::set_input`] does for each pair; false for an
    /// unknown instance (nothing is set).
    pub fn set_inputs<'a>(
        &mut self,
        id: InstanceId,
        values: impl IntoIterator<Item = (&'a str, f32)>,
    ) -> bool {
        if self.slot(id).is_none() {
            return false;
        }
        for (name, value) in values {
            self.set_input(id, name, value);
        }
        true
    }

    /// Sets the full state (level + pressed/released edges) of one named
    /// input action, readable through `env.input_action` /
    /// `env.input_pressed` / `env.input_released`; false for an unknown
    /// instance. Edges are pulses: they stay visible to exactly the first
    /// guest call after this set, then the runtime clears them (the level
    /// persists until overwritten). Set state immediately before the call
    /// that should consume the edge.
    pub fn set_action_state(
        &mut self,
        id: InstanceId,
        name: &str,
        state: crate::ScriptActionState,
    ) -> bool {
        match self.slot_mut(id) {
            Some(slot) => {
                slot.instance_mut().set_action_state(name, state);
                true
            }
            None => false,
        }
    }

    /// Sets many named action states at once, as [`Self::set_action_state`]
    /// does for each pair; false for an unknown instance (nothing is set).
    pub fn set_action_states<'a>(
        &mut self,
        id: InstanceId,
        values: impl IntoIterator<Item = (&'a str, crate::ScriptActionState)>,
    ) -> bool {
        if self.slot(id).is_none() {
            return false;
        }
        for (name, state) in values {
            self.set_action_state(id, name, state);
        }
        true
    }

    /// The latest value the script stored under `name` with `set_f32`.
    pub fn read_output(&self, id: InstanceId, name: &str) -> Option<f32> {
        self.slot(id)?.instance().read_output(name)
    }

    /// Takes the events queued with `emit_event` since the last call, oldest first.
    pub fn take_events(&mut self, id: InstanceId) -> Vec<ScriptEvent> {
        self.slot_mut(id)
            .map(|slot| slot.instance_mut().take_events())
            .unwrap_or_default()
    }

    /// Takes the commands queued with `emit_command` since the last call, oldest first.
    pub fn take_commands(&mut self, id: InstanceId) -> Vec<ScriptCommand> {
        self.slot_mut(id)
            .map(|slot| slot.instance_mut().take_commands())
            .unwrap_or_default()
    }

    /// Installs the world the script's `raycast` queries are answered from; false for an unknown
    /// instance.
    pub fn set_world_queries(&mut self, id: InstanceId, world: Box<dyn WorldQueries>) -> bool {
        match self.slot_mut(id) {
            Some(slot) => {
                slot.instance_mut().set_world_queries(world);
                true
            }
            None => false,
        }
    }

    /// Adds `dt` to the instance clock, then calls `on_update(dt)` with a fresh fuel budget.
    ///
    /// A trap or running out of fuel disables the instance. Action edges set
    /// before the call are cleared right after it (pulse semantics, F6-02).
    ///
    /// Frame budget (SCRIPT-03): when a per-frame fuel budget is set
    /// ([`Self::set_frame_fuel_budget`]) and already spent, the instance is
    /// skipped this frame (`Ok(())`, edges/clock untouched) instead of
    /// running over budget — hundreds of NPC scripts degrade to lower update
    /// rates rather than blowing the frame.
    pub fn update(&mut self, id: InstanceId, dt: f32) -> Result<(), ScriptError> {
        if self.frame_exhausted() {
            return Ok(());
        }
        let (result, used) = {
            let slot = self.live_slot(id)?;
            let result = slot.instance_mut().update(dt);
            let used = slot.instance().last_fuel_used();
            slot.instance_mut().clear_action_edges();
            (result, used)
        };
        self.frame_fuel_spent = self.frame_fuel_spent.saturating_add(used);
        match self.slot_mut(id) {
            Some(slot) => Self::disable_on_failure(slot, result),
            None => result,
        }
    }

    /// Resets the per-frame fuel spend. Call once per frame before updating
    /// instances (paired with [`Self::set_frame_fuel_budget`]).
    pub fn begin_frame(&mut self) {
        self.frame_fuel_spent = 0;
    }

    /// Sets (or clears, with `None`) the total fuel all instances may consume
    /// per frame. Per-instance fuel limits still apply inside each call.
    pub fn set_frame_fuel_budget(&mut self, budget: Option<u64>) {
        self.frame_fuel_budget = budget;
    }

    /// Fuel spent by instance calls since the last [`Self::begin_frame`].
    pub fn frame_fuel_spent(&self) -> u64 {
        self.frame_fuel_spent
    }

    fn frame_exhausted(&self) -> bool {
        self.frame_fuel_budget
            .is_some_and(|budget| self.frame_fuel_spent >= budget)
    }

    /// Calls an exported function `() -> i32` with a fresh fuel budget.
    ///
    /// An unknown export is an error but does not disable the instance.
    /// Action edges are cleared after the call, as in [`Self::update`].
    pub fn call_i32(&mut self, id: InstanceId, name: &str) -> Result<i32, ScriptError> {
        if self.frame_exhausted() {
            return Err(ScriptError::OutOfFuel);
        }
        let (result, used) = {
            let slot = self.live_slot(id)?;
            let result = slot.instance_mut().call_i32(name);
            let used = slot.instance().last_fuel_used();
            slot.instance_mut().clear_action_edges();
            (result, used)
        };
        self.frame_fuel_spent = self.frame_fuel_spent.saturating_add(used);
        match self.slot_mut(id) {
            Some(slot) => Self::disable_on_failure(slot, result),
            None => result,
        }
    }

    /// Removes and returns the instance's buffered log messages (empty for unknown ids).
    pub fn take_logs(&mut self, id: InstanceId) -> Vec<String> {
        self.slot_mut(id)
            .map(|slot| slot.instance_mut().take_logs())
            .unwrap_or_default()
    }

    /// Reads an exported `f32` global, if it exists.
    pub fn read_global_f32(&self, id: InstanceId, name: &str) -> Option<f32> {
        self.slot(id)?.instance().read_global_f32(name)
    }

    /// Whether the instance was disabled by a trap or fuel exhaustion.
    ///
    /// Unknown ids count as disabled.
    pub fn is_disabled(&self, id: InstanceId) -> bool {
        self.slot(id).is_none_or(|slot| slot.disabled)
    }

    fn slot(&self, id: InstanceId) -> Option<&Slot> {
        let slot = self.slots.get(usize::try_from(id.index).ok()?)?;
        (slot.generation == id.generation && slot.instance.is_some()).then_some(slot)
    }

    fn slot_mut(&mut self, id: InstanceId) -> Option<&mut Slot> {
        let slot = self.slots.get_mut(usize::try_from(id.index).ok()?)?;
        (slot.generation == id.generation && slot.instance.is_some()).then_some(slot)
    }

    fn live_slot(&mut self, id: InstanceId) -> Result<&mut Slot, ScriptError> {
        match self.slot_mut(id) {
            Some(slot) if !slot.disabled => Ok(slot),
            _ => Err(ScriptError::Disabled),
        }
    }

    fn disable_on_failure<T>(
        slot: &mut Slot,
        result: Result<T, ScriptError>,
    ) -> Result<T, ScriptError> {
        if matches!(result, Err(ScriptError::Trap(_) | ScriptError::OutOfFuel)) {
            slot.disabled = true;
        }
        result
    }
}

impl std::fmt::Debug for ScriptRuntime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScriptRuntime")
            .field("config", &self.config)
            .field("instances", &self.slots.len())
            .finish()
    }
}
