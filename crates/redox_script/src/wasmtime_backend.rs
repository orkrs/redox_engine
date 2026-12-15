//! `wasmtime` implementation of the script backend (Cranelift JIT, fuel metered).
//!
//! Only compiled with the `wasmtime` cargo feature; used to compare numbers with `wasmi`.

use std::collections::HashMap;
use std::sync::Mutex;

use wasmtime::{
    Caller, Config, Engine, Extern, Instance, Linker, Module, Store, StoreLimits,
    StoreLimitsBuilder, Trap, TypedFunc, Val,
};

use crate::WorldQueries;
use crate::{
    ScriptCommand, ScriptError, ScriptEvent,
    backend::{BackendInstance, ScriptBackend},
    config::ScriptConfig,
    host::{self, HostData},
};

/// Name of the entry point every script must export.
const UPDATE_EXPORT: &str = "on_update";
/// Name of the memory export host functions read from.
const MEMORY_EXPORT: &str = "memory";

/// Store data: the backend independent host state plus the wasmtime resource limits.
struct State {
    host: HostData,
    limits: StoreLimits,
}

/// Compiles modules with a shared fuel-metered `wasmtime` engine.
pub(crate) struct WasmtimeBackend {
    engine: Engine,
    /// Compiled modules by content hash (SCRIPT-02), shared across instances.
    cache: HashMap<u64, Module>,
}

impl WasmtimeBackend {
    pub(crate) fn new() -> Result<Self, ScriptError> {
        let mut config = Config::new();
        config.consume_fuel(true);
        let engine = Engine::new(&config).map_err(|e| ScriptError::Compile(format!("{e:#}")))?;
        Ok(Self {
            engine,
            cache: HashMap::new(),
        })
    }
}

impl ScriptBackend for WasmtimeBackend {
    fn instantiate(
        &mut self,
        wasm: &[u8],
        config: &ScriptConfig,
    ) -> Result<Box<dyn BackendInstance>, ScriptError> {
        let key = redox_asset::content_hash(wasm);
        let module = match self.cache.get(&key) {
            Some(m) => m.clone(),
            None => {
                let m = Module::new(&self.engine, wasm)
                    .map_err(|e| ScriptError::Compile(format!("{e:#}")))?;
                self.cache.insert(key, m.clone());
                m
            }
        };
        let linker = build_linker(&self.engine, config)?;

        let state = State {
            host: HostData::with_system_commands(config.api.commands_system),
            limits: StoreLimitsBuilder::new()
                .memory_size(config.memory_limit_bytes)
                .build(),
        };
        let mut store = Store::new(&self.engine, state);
        store.limiter(|state| &mut state.limits);
        store
            .set_fuel(config.fuel_per_call)
            .map_err(|e| ScriptError::Link(format!("{e:#}")))?;

        let instance = linker
            .instantiate(&mut store, &module)
            .map_err(|e| ScriptError::Link(format!("{e:#}")))?;
        let on_update = instance
            .get_typed_func::<f32, ()>(&mut store, UPDATE_EXPORT)
            .map_err(|_| ScriptError::MissingExport(UPDATE_EXPORT.to_string()))?;

        Ok(Box::new(WasmtimeInstance {
            store: Mutex::new(store),
            instance,
            on_update,
            fuel_per_call: config.fuel_per_call,
            last_fuel_used: 0,
        }))
    }
}

/// Defines only the host functions the permissions allow; everything else fails to link.
fn build_linker(engine: &Engine, config: &ScriptConfig) -> Result<Linker<State>, ScriptError> {
    let link_err = |e: wasmtime::Error| ScriptError::Link(format!("{e:#}"));
    let (permissions, api) = (config.permissions, config.api);
    let mut linker = Linker::new(engine);
    if permissions.log {
        linker.func_wrap("env", "log", host_log).map_err(link_err)?;
    }
    if permissions.time {
        linker
            .func_wrap("env", "time_seconds", |caller: Caller<'_, State>| {
                caller.data().host.clock
            })
            .map_err(link_err)?;
    }
    if api.state {
        linker
            .func_wrap("env", "get_f32", host_get_f32)
            .map_err(link_err)?;
        linker
            .func_wrap("env", "set_f32", host_set_f32)
            .map_err(link_err)?;
    }
    if api.input_actions {
        linker
            .func_wrap("env", "input_action", host_input_action)
            .map_err(link_err)?;
        linker
            .func_wrap("env", "input_pressed", host_input_pressed)
            .map_err(link_err)?;
        linker
            .func_wrap("env", "input_released", host_input_released)
            .map_err(link_err)?;
    }
    if api.events {
        linker
            .func_wrap("env", "emit_event", host_emit_event)
            .map_err(link_err)?;
        linker
            .func_wrap("env", "emit_command", host_emit_command)
            .map_err(link_err)?;
    }
    if api.world {
        linker
            .func_wrap("env", "raycast", host_raycast)
            .map_err(link_err)?;
        linker
            .func_wrap("env", "raycast_many", host_raycast_many)
            .map_err(link_err)?;
        linker
            .func_wrap("env", "raycast_entity", host_raycast_entity)
            .map_err(link_err)?;
    }
    if api.query {
        linker
            .func_wrap("env", "find_by_name", host_find_by_name)
            .map_err(link_err)?;
        linker
            .func_wrap("env", "find_by_tag", host_find_by_tag)
            .map_err(link_err)?;
        linker
            .func_wrap("env", "position_of", host_position_of)
            .map_err(link_err)?;
        linker
            .func_wrap("env", "overlap_sphere", host_overlap_sphere)
            .map_err(link_err)?;
        linker
            .func_wrap("env", "overlap_box", host_overlap_box)
            .map_err(link_err)?;
    }
    if api.entity_values {
        linker
            .func_wrap("env", "get_value_of", host_get_value_of)
            .map_err(link_err)?;
    }
    if api.nav {
        linker
            .func_wrap("env", "nav_path", host_nav_path)
            .map_err(link_err)?;
    }
    Ok(linker)
}

/// `env.find_by_name(name_ptr, name_len) -> i32`: the entity id, or -1 when no entity has the name.
fn host_find_by_name(mut caller: Caller<'_, State>, ptr: i32, len: i32) -> i32 {
    match read_name(&mut caller, ptr, len) {
        Some(name) => caller
            .data_mut()
            .host
            .find_by_name(&name)
            .map_or(-1, host::id_as_i32),
        None => -1,
    }
}

/// `env.find_by_tag(tag_ptr, tag_len, out_ptr, out_cap) -> i32`: writes up to `out_cap` ids and
/// returns how many were written; 0 on any invalid range.
fn host_find_by_tag(
    mut caller: Caller<'_, State>,
    tag_ptr: i32,
    tag_len: i32,
    out_ptr: i32,
    out_cap: i32,
) -> i32 {
    let Some(Extern::Memory(memory)) = caller.get_export(MEMORY_EXPORT) else {
        return 0;
    };
    let Some((range, granted)) =
        host::id_buffer_range(memory.data(&caller).len(), out_ptr, out_cap)
    else {
        return 0;
    };
    let Some(tag) = read_name(&mut caller, tag_ptr, tag_len) else {
        return 0;
    };
    let ids = caller.data_mut().host.find_by_tag(&tag, granted);
    host::write_ids(memory.data_mut(&mut caller), range, &ids)
}

/// `env.overlap_sphere(cx, cy, cz, radius, out_ptr, out_cap) -> i32`: writes the ids of the
/// entities overlapping the sphere and returns how many were written.
fn host_overlap_sphere(
    mut caller: Caller<'_, State>,
    cx: f32,
    cy: f32,
    cz: f32,
    radius: f32,
    out_ptr: i32,
    out_cap: i32,
) -> i32 {
    let Some(Extern::Memory(memory)) = caller.get_export(MEMORY_EXPORT) else {
        return 0;
    };
    let Some((range, granted)) =
        host::id_buffer_range(memory.data(&caller).len(), out_ptr, out_cap)
    else {
        return 0;
    };
    let ids = caller
        .data_mut()
        .host
        .overlap_sphere([cx, cy, cz], radius, granted);
    host::write_ids(memory.data_mut(&mut caller), range, &ids)
}

/// `env.overlap_box(cx, cy, cz, hx, hy, hz, out_ptr, out_cap) -> i32`: as `overlap_sphere`, for
/// an axis aligned box given by its centre and half extents.
#[allow(clippy::too_many_arguments)]
fn host_overlap_box(
    mut caller: Caller<'_, State>,
    cx: f32,
    cy: f32,
    cz: f32,
    hx: f32,
    hy: f32,
    hz: f32,
    out_ptr: i32,
    out_cap: i32,
) -> i32 {
    let Some(Extern::Memory(memory)) = caller.get_export(MEMORY_EXPORT) else {
        return 0;
    };
    let Some((range, granted)) =
        host::id_buffer_range(memory.data(&caller).len(), out_ptr, out_cap)
    else {
        return 0;
    };
    let ids = caller
        .data_mut()
        .host
        .overlap_box([cx, cy, cz], [hx, hy, hz], granted);
    host::write_ids(memory.data_mut(&mut caller), range, &ids)
}

/// `env.get_value_of(id, key_ptr, key_len, out_ptr) -> i32`: writes the named value of entity
/// `id` as `f32` and returns 1, or returns 0 when the entity has no such value.
fn host_get_value_of(
    mut caller: Caller<'_, State>,
    id: i32,
    key_ptr: i32,
    key_len: i32,
    out_ptr: i32,
) -> i32 {
    let Some(Extern::Memory(memory)) = caller.get_export(MEMORY_EXPORT) else {
        return 0;
    };
    let Some(out) = host::guest_range(memory.data(&caller).len(), out_ptr, host::VALUE_BYTES)
    else {
        return 0;
    };
    let Some(key) = read_name(&mut caller, key_ptr, key_len) else {
        return 0;
    };
    let Some(value) = u32::try_from(id)
        .ok()
        .and_then(|id| caller.data_mut().host.get_value(id, &key))
    else {
        return 0;
    };
    memory.data_mut(&mut caller)[out].copy_from_slice(&value.to_le_bytes());
    1
}

/// `env.nav_path(from_ptr, to_ptr, out_ptr, out_cap) -> i32`: writes the points of a walkable
/// path (three `f32` each) and returns their number; 0 when there is no path or a range is bad.
fn host_nav_path(
    mut caller: Caller<'_, State>,
    from_ptr: i32,
    to_ptr: i32,
    out_ptr: i32,
    out_cap: i32,
) -> i32 {
    let Some(Extern::Memory(memory)) = caller.get_export(MEMORY_EXPORT) else {
        return 0;
    };
    let data = memory.data(&caller);
    let Some((range, granted)) = host::point_buffer_range(data.len(), out_ptr, out_cap) else {
        return 0;
    };
    let (Some(from), Some(to)) = (
        host::read_vec3(data, from_ptr),
        host::read_vec3(data, to_ptr),
    ) else {
        return 0;
    };
    let path = caller.data_mut().host.nav_path(from, to, granted);
    host::write_points(memory.data_mut(&mut caller), range, &path)
}

/// `env.position_of(id, out_ptr) -> i32`: writes the position (three `f32`) and returns 1, or 0
/// when the entity is unknown or the output does not fit in memory.
fn host_position_of(mut caller: Caller<'_, State>, id: i32, out_ptr: i32) -> i32 {
    let Some(Extern::Memory(memory)) = caller.get_export(MEMORY_EXPORT) else {
        return 0;
    };
    let Some(out) = host::guest_range(memory.data(&caller).len(), out_ptr, host::VEC3_BYTES) else {
        return 0;
    };
    let Some(position) = u32::try_from(id)
        .ok()
        .and_then(|id| caller.data_mut().host.position_of(id))
    else {
        return 0;
    };
    memory.data_mut(&mut caller)[out].copy_from_slice(&host::answer_bytes(&position));
    1
}

/// `env.raycast_entity(origin_ptr, dir_ptr, max_distance, out_ptr) -> i32`: writes the id and the
/// distance of the first entity hit (`u32`, `f32`) and returns 1; returns 0 on a miss.
fn host_raycast_entity(
    mut caller: Caller<'_, State>,
    origin_ptr: i32,
    dir_ptr: i32,
    max_distance: f32,
    out_ptr: i32,
) -> i32 {
    let Some(Extern::Memory(memory)) = caller.get_export(MEMORY_EXPORT) else {
        return 0;
    };
    let data = memory.data(&caller);
    let Some(out) = host::guest_range(data.len(), out_ptr, host::HIT_BYTES) else {
        return 0;
    };
    let (Some(origin), Some(direction)) = (
        host::read_vec3(data, origin_ptr),
        host::read_vec3(data, dir_ptr),
    ) else {
        return 0;
    };
    let Some((id, distance)) =
        caller
            .data_mut()
            .host
            .raycast_entity(origin, direction, max_distance)
    else {
        return 0;
    };
    memory.data_mut(&mut caller)[out].copy_from_slice(&host::hit_bytes(id, distance));
    1
}

/// `env.log(ptr, len)`: copies a bounded slice of guest memory into the log buffer.
///
/// Out-of-bounds ranges are ignored (and reported through the `log` crate) instead of trapping.
fn host_log(mut caller: Caller<'_, State>, ptr: i32, len: i32) {
    let Some(Extern::Memory(memory)) = caller.get_export(MEMORY_EXPORT) else {
        log::warn!("script called log without exporting `{MEMORY_EXPORT}`");
        return;
    };
    let range = u32::try_from(ptr)
        .ok()
        .zip(u32::try_from(len).ok())
        .and_then(|(start, len)| {
            let start = usize::try_from(start).ok()?;
            Some(start..start.checked_add(usize::try_from(len).ok()?)?)
        });
    let bytes = range.and_then(|range| memory.data(&caller).get(range).map(<[u8]>::to_vec));
    match bytes {
        Some(bytes) => caller.data_mut().host.push_log(&bytes),
        None => log::warn!("script passed an out-of-bounds range to log ({ptr}, {len})"),
    }
}

/// Reads a script supplied name from the guest memory export; `None` when invalid.
fn read_name(caller: &mut Caller<'_, State>, ptr: i32, len: i32) -> Option<String> {
    let Some(Extern::Memory(memory)) = caller.get_export(MEMORY_EXPORT) else {
        return None;
    };
    host::read_name(memory.data(&*caller), ptr, len).map(str::to_owned)
}

/// `env.get_f32(name_ptr, name_len) -> f32`: 0.0 for unknown or invalid names.
fn host_get_f32(mut caller: Caller<'_, State>, ptr: i32, len: i32) -> f32 {
    match read_name(&mut caller, ptr, len) {
        Some(name) => caller.data().host.input(&name),
        None => 0.0,
    }
}

/// `env.set_f32(name_ptr, name_len, value)`: invalid names are ignored.
fn host_set_f32(mut caller: Caller<'_, State>, ptr: i32, len: i32, value: f32) {
    if let Some(name) = read_name(&mut caller, ptr, len) {
        caller.data_mut().host.set_output(&name, value);
    }
}

/// `env.input_action(name_ptr, name_len) -> f32`: action level, 0.0 when unset.
fn host_input_action(mut caller: Caller<'_, State>, ptr: i32, len: i32) -> f32 {
    match read_name(&mut caller, ptr, len) {
        Some(name) => caller.data().host.action(&name).value,
        None => 0.0,
    }
}

/// `env.input_pressed(name_ptr, name_len) -> i32`: 1 while the pressed edge lives.
fn host_input_pressed(mut caller: Caller<'_, State>, ptr: i32, len: i32) -> i32 {
    match read_name(&mut caller, ptr, len) {
        Some(name) => i32::from(caller.data().host.action(&name).pressed),
        None => 0,
    }
}

/// `env.input_released(name_ptr, name_len) -> i32`: 1 while the released edge lives.
fn host_input_released(mut caller: Caller<'_, State>, ptr: i32, len: i32) -> i32 {
    match read_name(&mut caller, ptr, len) {
        Some(name) => i32::from(caller.data().host.action(&name).released),
        None => 0,
    }
}

/// `env.emit_event(name_ptr, name_len, value)`: invalid names are ignored.
fn host_emit_event(mut caller: Caller<'_, State>, ptr: i32, len: i32, value: f32) {
    if let Some(name) = read_name(&mut caller, ptr, len) {
        caller.data_mut().host.emit(&name, value);
    }
}

/// `env.emit_command(name_ptr, name_len, a, b, c)`: invalid names are ignored.
fn host_emit_command(mut caller: Caller<'_, State>, ptr: i32, len: i32, a: f32, b: f32, c: f32) {
    if let Some(name) = read_name(&mut caller, ptr, len) {
        caller.data_mut().host.emit_command(&name, [a, b, c]);
    }
}

/// `env.raycast(ox, oy, oz, dx, dy, dz, max_distance) -> f32`: the hit distance or -1.0.
fn host_raycast(
    mut caller: Caller<'_, State>,
    ox: f32,
    oy: f32,
    oz: f32,
    dx: f32,
    dy: f32,
    dz: f32,
    max_distance: f32,
) -> f32 {
    caller
        .data_mut()
        .host
        .raycast([ox, oy, oz], [dx, dy, dz], max_distance)
}

/// `env.raycast_many(rays_ptr, count, out_ptr) -> i32`: answers a batch of ray records.
///
/// Returns `count` when the batch was processed and 0 (writing nothing) on any invalid range.
fn host_raycast_many(
    mut caller: Caller<'_, State>,
    rays_ptr: i32,
    count: i32,
    out_ptr: i32,
) -> i32 {
    let Some(Extern::Memory(memory)) = caller.get_export(MEMORY_EXPORT) else {
        return 0;
    };
    let Some((rays, out)) =
        host::batch_ranges(memory.data(&caller).len(), rays_ptr, count, out_ptr)
    else {
        return 0;
    };
    let records = memory.data(&caller)[rays].to_vec();
    let Some(answers) = caller.data_mut().host.raycast_batch(&records) else {
        return 0;
    };
    memory.data_mut(&mut caller)[out].copy_from_slice(&host::answer_bytes(&answers));
    count
}

/// A live `wasmtime` instance with its own store.
///
/// The store sits behind a mutex only because reading a global needs `&mut Store` in wasmtime
/// while the runtime API reads globals through `&self`.
struct WasmtimeInstance {
    store: Mutex<Store<State>>,
    instance: Instance,
    on_update: TypedFunc<f32, ()>,
    fuel_per_call: u64,
    last_fuel_used: u64,
}

/// Exclusive access to a store behind a mutex; a poisoned lock is still usable here.
fn store_mut(store: &mut Mutex<Store<State>>) -> &mut Store<State> {
    store
        .get_mut()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl BackendInstance for WasmtimeInstance {
    fn update(&mut self, dt: f32) -> Result<(), ScriptError> {
        let store = store_mut(&mut self.store);
        store.data_mut().host.clock += dt;
        store.data_mut().host.begin_call();
        store
            .set_fuel(self.fuel_per_call)
            .map_err(|e| ScriptError::Trap(format!("{e:#}")))?;
        let result = self.on_update.call(&mut *store, dt).map_err(map_call_error);
        self.last_fuel_used = self
            .fuel_per_call
            .saturating_sub(store.get_fuel().unwrap_or(0));
        result
    }

    fn call_i32(&mut self, name: &str) -> Result<i32, ScriptError> {
        let store = store_mut(&mut self.store);
        let func = self
            .instance
            .get_typed_func::<(), i32>(&mut *store, name)
            .map_err(|_| ScriptError::MissingExport(name.to_string()))?;
        store.data_mut().host.begin_call();
        store
            .set_fuel(self.fuel_per_call)
            .map_err(|e| ScriptError::Trap(format!("{e:#}")))?;
        let result = func.call(&mut *store, ()).map_err(map_call_error);
        self.last_fuel_used = self
            .fuel_per_call
            .saturating_sub(store.get_fuel().unwrap_or(0));
        result
    }

    fn last_fuel_used(&self) -> u64 {
        self.last_fuel_used
    }

    fn take_logs(&mut self) -> Vec<String> {
        store_mut(&mut self.store).data_mut().host.take_logs()
    }

    fn set_input(&mut self, name: &str, value: f32) {
        store_mut(&mut self.store)
            .data_mut()
            .host
            .set_input(name, value);
    }

    fn set_action_state(&mut self, name: &str, state: crate::ScriptActionState) {
        store_mut(&mut self.store)
            .data_mut()
            .host
            .set_action(name, state);
    }

    fn clear_action_edges(&mut self) {
        store_mut(&mut self.store)
            .data_mut()
            .host
            .clear_action_edges();
    }

    fn actions(&self) -> Vec<(String, crate::ScriptActionState)> {
        self.store
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .data()
            .host
            .actions_snapshot()
    }

    fn read_output(&self, name: &str) -> Option<f32> {
        self.store.lock().ok()?.data().host.output(name)
    }

    fn inputs(&self) -> Vec<(String, f32)> {
        self.store
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .data()
            .host
            .inputs_snapshot()
    }

    fn take_events(&mut self) -> Vec<ScriptEvent> {
        store_mut(&mut self.store).data_mut().host.take_events()
    }

    fn take_commands(&mut self) -> Vec<ScriptCommand> {
        store_mut(&mut self.store).data_mut().host.take_commands()
    }

    fn set_world_queries(&mut self, world: Box<dyn WorldQueries>) {
        store_mut(&mut self.store).data_mut().host.set_world(world);
    }

    fn take_world_queries(&mut self) -> Option<Box<dyn WorldQueries>> {
        store_mut(&mut self.store).data_mut().host.take_world()
    }

    fn outputs_snapshot(&self) -> Vec<(String, f32)> {
        self.store
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .data()
            .host
            .outputs_snapshot()
    }

    fn set_output(&mut self, name: &str, value: f32) {
        store_mut(&mut self.store)
            .data_mut()
            .host
            .set_output(name, value);
    }

    fn clock_seconds(&self) -> f32 {
        self.store
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .data()
            .host
            .clock
    }

    fn restore_clock(&mut self, seconds: f32) {
        store_mut(&mut self.store).data_mut().host.clock = seconds;
    }

    fn restore_events(&mut self, events: Vec<ScriptEvent>) {
        store_mut(&mut self.store)
            .data_mut()
            .host
            .restore_events(events);
    }

    fn restore_commands(&mut self, commands: Vec<ScriptCommand>) {
        store_mut(&mut self.store)
            .data_mut()
            .host
            .restore_commands(commands);
    }

    fn restore_logs(&mut self, logs: Vec<String>) {
        store_mut(&mut self.store)
            .data_mut()
            .host
            .restore_logs(logs);
    }

    fn read_global_f32(&self, name: &str) -> Option<f32> {
        let mut store = self.store.lock().ok()?;
        let global = self.instance.get_global(&mut *store, name)?;
        match global.get(&mut *store) {
            Val::F32(bits) => Some(f32::from_bits(bits)),
            _ => None,
        }
    }
}

fn map_call_error(error: wasmtime::Error) -> ScriptError {
    match error.downcast_ref::<Trap>() {
        Some(Trap::OutOfFuel) => ScriptError::OutOfFuel,
        _ => ScriptError::Trap(format!("{error:#}")),
    }
}
