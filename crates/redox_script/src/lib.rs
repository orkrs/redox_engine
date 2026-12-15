//! WebAssembly scripting for the RedOx Engine (see ADR 0005/0006 and `docs/SCRIPTING_GUIDE.md`).
//!
//! A [`ScriptRuntime`] hosts sandboxed script instances. Every call gets a fuel budget, memory
//! is capped, and host functions (`env.log`, `env.time_seconds`, `env.get_f32`, `env.set_f32`, `env.emit_event`, `env.emit_command`, `env.raycast`, `env.raycast_many`) are only linked when permitted.
//! A trap or fuel exhaustion disables just the offending instance.

#![warn(missing_docs)]
#![cfg_attr(test, allow(clippy::unwrap_used))]

#[cfg(test)]
mod api_tests;
mod backend;
mod config;
mod error;
mod host;
mod runtime;
mod wasmi_backend;
#[cfg(feature = "wasmtime")]
mod wasmtime_backend;
mod watch;
mod world;

pub use config::{ApiPermissions, Permissions, ScriptConfig};
pub use error::ScriptError;
pub use runtime::{BackendKind, ScriptRuntime};
pub use watch::{ScriptWatcher, WatchEvent};
pub use world::{ScriptEntityId, WorldQueries};

/// A named event emitted by a script with `env.emit_event`.
#[derive(Clone, Debug, PartialEq)]
pub struct ScriptEvent {
    /// Event name (at most 64 bytes of UTF-8).
    pub name: String,
    /// Payload value.
    pub value: f32,
}

/// A command emitted by a script with `env.emit_command`: a name and three numbers.
#[derive(Clone, Debug, PartialEq)]
pub struct ScriptCommand {
    /// Command name (at most 64 bytes of UTF-8).
    pub name: String,
    /// The three arguments, in the order the script passed them.
    pub args: [f32; 3],
}

/// Full state of one named input action for a script (F6-02).
///
/// The host sets this before a call; the script reads it through
/// `env.input_action` (level), `env.input_pressed` and `env.input_released`
/// (edges). Edges are pulses: the runtime clears `pressed`/`released`
/// after the first guest call that follows the set, while `value`
/// persists until overwritten (like plain named inputs).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScriptActionState {
    /// Analog/level value of the action (0.0..=1.0 for digital actions).
    pub value: f32,
    /// Became active since the previous guest call.
    pub pressed: bool,
    /// Became inactive since the previous guest call.
    pub released: bool,
}

/// Handle of an instance created by [`ScriptRuntime::instantiate`].
///
/// Generational (SCRIPT-01): the index selects a runtime slot and the
/// generation distinguishes successive occupants of that slot, so a stale id
/// can never address a newer instance that reused the slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct InstanceId {
    index: u32,
    generation: u32,
}

impl InstanceId {
    /// An id that never resolves to a live instance.
    pub const INVALID: Self = Self {
        index: u32::MAX,
        generation: 0,
    };

    /// Builds an id from raw parts (tests, save-game migration).
    pub fn from_raw(index: u32, generation: u32) -> Self {
        Self { index, generation }
    }

    /// Slot index inside the runtime.
    pub fn index(&self) -> u32 {
        self.index
    }

    /// Occupant generation of the slot.
    pub fn generation(&self) -> u32 {
        self.generation
    }
}
