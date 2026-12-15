//! The private engine abstraction: a backend compiles modules into instances.

use crate::{
    ScriptActionState, ScriptCommand, ScriptError, ScriptEvent, WorldQueries, config::ScriptConfig,
};

/// A WebAssembly engine able to turn module bytes into runnable instances.
pub(crate) trait ScriptBackend {
    /// Compiles, links (honouring the permissions) and instantiates `wasm`.
    ///
    /// The module must export `on_update(f32)`.
    fn instantiate(
        &mut self,
        wasm: &[u8],
        config: &ScriptConfig,
    ) -> Result<Box<dyn BackendInstance>, ScriptError>;
}

/// One instantiated script, owned by the runtime.
pub(crate) trait BackendInstance {
    /// Adds `dt` to the clock and calls `on_update(dt)` with a fresh fuel budget.
    fn update(&mut self, dt: f32) -> Result<(), ScriptError>;
    /// Calls the exported `() -> i32` function `name` with a fresh fuel budget.
    fn call_i32(&mut self, name: &str) -> Result<i32, ScriptError>;
    /// Removes and returns the buffered log messages.
    fn take_logs(&mut self) -> Vec<String>;
    /// Reads an exported `f32` global.
    fn read_global_f32(&self, name: &str) -> Option<f32>;
    /// Sets a named input readable by the script.
    fn set_input(&mut self, name: &str, value: f32);
    /// Sets the full state (level + edges) of a named input action.
    fn set_action_state(&mut self, name: &str, state: ScriptActionState);
    /// Clears pressed/released edges on every action (levels persist).
    fn clear_action_edges(&mut self);
    /// Copies every action state set so far (used when the module is reloaded).
    fn actions(&self) -> Vec<(String, ScriptActionState)>;
    /// Copies every input set so far (used when the module is reloaded).
    fn inputs(&self) -> Vec<(String, f32)>;
    /// Latest value the script stored under `name`.
    fn read_output(&self, name: &str) -> Option<f32>;
    /// Removes and returns the queued events.
    fn take_events(&mut self) -> Vec<ScriptEvent>;
    /// Removes and returns the queued commands.
    fn take_commands(&mut self) -> Vec<ScriptCommand>;
    /// Installs the world answering `env.raycast`.
    fn set_world_queries(&mut self, world: Box<dyn WorldQueries>);
    /// Takes the installed world queries out (hot-reload migration, F6-03).
    fn take_world_queries(&mut self) -> Option<Box<dyn WorldQueries>>;
    /// Copies every output stored so far (hot-reload migration).
    fn outputs_snapshot(&self) -> Vec<(String, f32)>;
    /// Stores an output value (hot-reload migration).
    fn set_output(&mut self, name: &str, value: f32);
    /// Accumulated guest clock seconds (hot-reload migration).
    fn clock_seconds(&self) -> f32;
    /// Restores the guest clock after a reload.
    fn restore_clock(&mut self, seconds: f32);
    /// Fuel consumed by the most recent `update`/`call_i32` (0 if unknown).
    /// Feeds the runtime's per-frame fuel budget (SCRIPT-03).
    fn last_fuel_used(&self) -> u64 {
        0
    }
    /// Re-queues events carried over a reload (capped like `emit`).
    fn restore_events(&mut self, events: Vec<ScriptEvent>);
    /// Re-queues commands carried over a reload (capped like `emit_command`).
    fn restore_commands(&mut self, commands: Vec<ScriptCommand>);
    /// Re-buffers log lines carried over a reload.
    fn restore_logs(&mut self, logs: Vec<String>);
}
