//! Runtime configuration: permissions, memory limit and fuel budget.

/// Default per-instance linear memory limit (16 MiB).
const DEFAULT_MEMORY_LIMIT_BYTES: usize = 16 * 1024 * 1024;
/// Default fuel budget granted to every call into a script.
const DEFAULT_FUEL_PER_CALL: u64 = 1_000_000;

/// Host capabilities a script may import from the `"env"` module.
///
/// Importing a host function whose permission is not granted fails at instantiation with
/// [`ScriptError::Link`](crate::ScriptError::Link).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Permissions {
    /// Allows importing `env.log(ptr, len)`.
    pub log: bool,
    /// Allows importing `env.time_seconds() -> f32`.
    pub time: bool,
}

impl Permissions {
    /// Every host function is permitted.
    pub const fn all() -> Self {
        Self {
            log: true,
            time: true,
        }
    }

    /// No host function is permitted; only self-contained modules can be instantiated.
    pub const fn none() -> Self {
        Self {
            log: false,
            time: false,
        }
    }
}

/// Host API functions a script may import (`get_f32`, `set_f32`, `emit_event`, `raycast`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ApiPermissions {
    /// Allows importing `env.get_f32` and `env.set_f32`.
    pub state: bool,
    /// Allows importing `env.emit_event`.
    pub events: bool,
    /// Allows importing `env.raycast` and `env.raycast_many`, and `env.raycast_entity`.
    pub world: bool,
    /// Allows importing the entity lookup and position queries: `env.find_by_name`,
    /// `env.find_by_tag`, `env.position_of`, `env.overlap_sphere` and `env.overlap_box`.
    pub query: bool,
    /// Allows importing `env.get_value_of`, which reads a named value of another entity.
    pub entity_values: bool,
    /// Allows importing `env.nav_path`.
    pub nav: bool,
    /// Allows `sys.`-prefixed commands (`sys.spawn`, `sys.despawn`, `sys.set_position`,
    /// `sys.set_active`), which the host applies after the call. Other commands are game commands
    /// and are not affected by this switch.
    pub commands_system: bool,
    /// Allows importing the action-input queries `env.input_action`, `env.input_pressed`
    /// and `env.input_released` (F6-02). Named f32 inputs (`env.get_f32`) are the older
    /// `state` switch and stay available in every profile that permits `state`.
    pub input_actions: bool,
}

impl ApiPermissions {
    /// Every API function is permitted, including the host API v2 additions.
    pub const fn all() -> Self {
        Self {
            state: true,
            events: true,
            world: true,
            query: true,
            entity_values: true,
            nav: true,
            commands_system: true,
            input_actions: true,
        }
    }

    /// The host API v1 surface only: `state`, `events` and `world` are permitted, every v2 switch
    /// (`query`, `entity_values`, `nav`, `commands_system`) is off. A script importing a v2
    /// function fails to link under this configuration.
    pub const fn v1_only() -> Self {
        Self {
            state: true,
            events: true,
            world: true,
            query: false,
            entity_values: false,
            nav: false,
            commands_system: false,
            input_actions: false,
        }
    }

    /// No API function is permitted.
    pub const fn none() -> Self {
        Self {
            state: false,
            events: false,
            world: false,
            query: false,
            entity_values: false,
            nav: false,
            commands_system: false,
            input_actions: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permissions_default_to_off() {
        let none = ApiPermissions::none();
        assert!(!none.query && !none.entity_values && !none.nav);
        assert!(!none.world && !none.commands_system);
        let all = ApiPermissions::all();
        assert!(all.query && all.entity_values && all.nav && all.world);
        assert!(all.commands_system);
    }

    #[test]
    fn v1_only_disables_the_new_imports() {
        let v1 = ApiPermissions::v1_only();
        assert!(v1.state && v1.events && v1.world);
        assert!(!v1.query && !v1.entity_values && !v1.nav && !v1.commands_system);
    }
}

/// Limits and permissions applied to every instance of a [`ScriptRuntime`](crate::ScriptRuntime).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScriptConfig {
    /// Maximum size of a guest linear memory in bytes. Growth beyond it makes `memory.grow`
    /// return -1; a module whose initial memory exceeds it fails to instantiate.
    pub memory_limit_bytes: usize,
    /// Fuel granted at the start of every call (`update`, `call_i32`). Running out disables
    /// the instance.
    pub fuel_per_call: u64,
    /// Host functions the scripts may import.
    pub permissions: Permissions,
    /// Host API v1a functions the scripts may import.
    pub api: ApiPermissions,
}

impl Default for ScriptConfig {
    /// 16 MiB of memory, 1,000,000 fuel per call and all permissions granted.
    fn default() -> Self {
        Self {
            memory_limit_bytes: DEFAULT_MEMORY_LIMIT_BYTES,
            fuel_per_call: DEFAULT_FUEL_PER_CALL,
            permissions: Permissions::all(),
            api: ApiPermissions::all(),
        }
    }
}
