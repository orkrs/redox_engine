//! Named values, events, commands and the single ray query that every script can use.

use crate::host;

/// Longest name the host accepts, in bytes.
pub const MAX_NAME_BYTES: usize = 64;

/// Prefix the host reserves for system commands (`sys.spawn.<prefab>`, `sys.despawn.<id>`, ...).
const SYSTEM_PREFIX: &str = "sys.";

/// Reads the input `name` that the host set before this update. Unknown names read as `0.0`.
pub fn input(name: &str) -> f32 {
    host::get_f32(name)
}

/// Writes the output `name`; the host reads it back after the update. Invalid names are ignored.
pub fn output(name: &str, value: f32) {
    host::set_f32(name, value);
}

/// Level of the named input action `name` (0.0 when never set). Digital
/// actions read 0.0/1.0; analog actions read their axis value.
pub fn action(name: &str) -> f32 {
    host::input_action(name)
}

/// Whether action `name` became active since the previous guest call.
///
/// Edges are pulses: the host clears them after the first call that follows
/// the set, so `action_pressed` is true for exactly one update per press.
pub fn action_pressed(name: &str) -> bool {
    host::input_pressed(name) != 0
}

/// Whether action `name` became inactive since the previous guest call
/// (pulse semantics as in [`action_pressed`]).
pub fn action_released(name: &str) -> bool {
    host::input_released(name) != 0
}

/// Emits the event `name` with `value`. The host collects events of this call (at most 256).
pub fn emit(name: &str, value: f32) {
    host::emit_event(name, value);
}

/// Emits the command `name` with three numbers. The host applies the commands after the call,
/// in the order they were emitted. Names starting with `sys.` are system commands.
pub fn command(name: &str, a: f32, b: f32, c: f32) {
    host::emit_command(name, [a, b, c]);
}

/// Emits the system command `sys.<operation>`, for example `system_command("spawn.crate", x, y, z)`.
/// Operations that do not fit in [`MAX_NAME_BYTES`] together with the prefix are not sent.
pub fn system_command(operation: &str, a: f32, b: f32, c: f32) {
    let mut buffer = [0u8; MAX_NAME_BYTES];
    let total = SYSTEM_PREFIX.len() + operation.len();
    if total > MAX_NAME_BYTES {
        return;
    }
    buffer[..SYSTEM_PREFIX.len()].copy_from_slice(SYSTEM_PREFIX.as_bytes());
    buffer[SYSTEM_PREFIX.len()..total].copy_from_slice(operation.as_bytes());
    // The prefix and the operation are both valid UTF-8, so the joined bytes are too.
    if let Ok(name) = core::str::from_utf8(&buffer[..total]) {
        command(name, a, b, c);
    }
}

/// Distance from `origin` along the unit-length `direction` to the first solid surface within
/// `max_distance`, or `None` when nothing is hit (also when the host has no world).
pub fn raycast(origin: [f32; 3], direction: [f32; 3], max_distance: f32) -> Option<f32> {
    let distance = host::raycast(origin, direction, max_distance);
    (distance >= 0.0).then_some(distance)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::{fake_reset, fake_with};

    #[test]
    fn input_reads_preset_values_and_defaults_to_zero() {
        fake_reset();
        fake_with(|h| {
            h.inputs.insert("px".into(), 3.5);
        });
        assert_eq!(input("px"), 3.5);
        assert_eq!(input("unknown"), 0.0);
    }

    #[test]
    fn output_is_recorded_by_name() {
        fake_reset();
        output("score", 42.0);
        assert_eq!(fake_with(|h| h.outputs.get("score").copied()), Some(42.0));
    }

    #[test]
    fn emit_and_command_preserve_order_and_payloads() {
        fake_reset();
        emit("coin", 2.0);
        emit("gem", 1.0);
        command("move", 1.0, 2.0, 3.0);
        let (events, commands) = fake_with(|h| (h.events.clone(), h.commands.clone()));
        assert_eq!(
            events,
            vec![("coin".to_string(), 2.0), ("gem".to_string(), 1.0)]
        );
        assert_eq!(commands, vec![("move".to_string(), [1.0, 2.0, 3.0])]);
    }

    #[test]
    fn system_command_adds_the_prefix_and_drops_overlong_names() {
        fake_reset();
        system_command("spawn.crate", 1.0, 2.0, 3.0);
        let long = "x".repeat(MAX_NAME_BYTES);
        system_command(&long, 0.0, 0.0, 0.0);
        let commands = fake_with(|h| h.commands.clone());
        assert_eq!(
            commands,
            vec![("sys.spawn.crate".to_string(), [1.0, 2.0, 3.0])],
            "overlong operation must be dropped silently"
        );
    }

    #[test]
    fn raycast_maps_negative_to_none() {
        fake_reset();
        assert_eq!(raycast([0.0; 3], [0.0, 0.0, -1.0], 10.0), None);
        fake_with(|h| h.raycast = 2.5);
        assert_eq!(raycast([0.0; 3], [0.0, 0.0, -1.0], 10.0), Some(2.5));
    }

    #[test]
    fn actions_read_level_and_edges_with_unknown_defaults() {
        fake_reset();
        assert_eq!(action("jump"), 0.0);
        assert!(!action_pressed("jump"));
        assert!(!action_released("jump"));

        fake_with(|h| {
            h.actions.insert(
                "jump".into(),
                crate::host::FakeAction {
                    value: 1.0,
                    pressed: true,
                    released: false,
                },
            );
            h.actions.insert(
                "move".into(),
                crate::host::FakeAction {
                    value: -0.5,
                    pressed: false,
                    released: true,
                },
            );
        });
        assert_eq!(action("jump"), 1.0);
        assert!(action_pressed("jump"));
        assert!(!action_released("jump"));
        assert_eq!(action("move"), -0.5);
        assert!(!action_pressed("move"));
        assert!(action_released("move"));
    }
}
