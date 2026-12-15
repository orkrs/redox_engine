//! Specification (tests first) for hot reload of a script module (SCR-01, F6-03 migration).
//!
//! `reload` replaces the module of an existing instance id. Host-side state migrates
//! automatically: inputs, action levels, outputs, queued events/commands, buffered logs, the
//! clock, and the installed world queries. Guest memory (globals/statics) starts over. A failed
//! reload leaves the old module — including its queued state — running. A trapped (disabled)
//! instance is enabled again by a successful reload.

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::rc::Rc;

use redox_script::{
    BackendKind, InstanceId, ScriptConfig, ScriptError, ScriptRuntime, WorldQueries,
};

fn wasm(text: &str) -> Vec<u8> {
    wat::parse_str(text).expect("valid wat")
}

fn backends() -> Vec<BackendKind> {
    #[cfg_attr(not(feature = "wasmtime"), allow(unused_mut))]
    let mut kinds = vec![BackendKind::Wasmi];
    #[cfg(feature = "wasmtime")]
    kinds.push(BackendKind::Wasmtime);
    kinds
}

fn runtime(kind: BackendKind) -> ScriptRuntime {
    ScriptRuntime::with_backend(ScriptConfig::default(), kind).unwrap()
}

/// Reads the input `in` and stores `out = in + 1`.
const V1: &str = r#"
(module
  (import "env" "get_f32" (func $g (param i32 i32) (result f32)))
  (import "env" "set_f32" (func $s (param i32 i32 f32)))
  (memory (export "memory") 1)
  (data (i32.const 0) "inout")
  (func (export "on_update") (param f32)
    (call $s (i32.const 2) (i32.const 3)
      (f32.add (call $g (i32.const 0) (i32.const 2)) (f32.const 1)))))
"#;

/// Same as `V1` but stores `out = in + 100`.
const V2: &str = r#"
(module
  (import "env" "get_f32" (func $g (param i32 i32) (result f32)))
  (import "env" "set_f32" (func $s (param i32 i32 f32)))
  (memory (export "memory") 1)
  (data (i32.const 0) "inout")
  (func (export "on_update") (param f32)
    (call $s (i32.const 2) (i32.const 3)
      (f32.add (call $g (i32.const 0) (i32.const 2)) (f32.const 100)))))
"#;

/// Compiles and links, but has no `on_update` export.
const NO_UPDATE: &str = r#"(module (memory (export "memory") 1))"#;

/// Traps on every update.
const TRAPS: &str = r#"
(module
  (memory (export "memory") 1)
  (func (export "on_update") (param f32) unreachable))
"#;

/// Queues one event `done` and one command `cmd` on every update.
const EMITS: &str = r#"
(module
  (import "env" "emit_event" (func $e (param i32 i32 f32)))
  (import "env" "emit_command" (func $c (param i32 i32 f32 f32 f32)))
  (memory (export "memory") 1)
  (data (i32.const 0) "done")
  (data (i32.const 16) "cmd")
  (func (export "on_update") (param f32)
    (call $e (i32.const 0) (i32.const 4) (f32.const 1))
    (call $c (i32.const 16) (i32.const 3) (f32.const 1) (f32.const 2) (f32.const 3))))
"#;

#[test]
fn reload_swaps_the_logic_and_keeps_the_inputs() {
    for kind in backends() {
        let mut rt = runtime(kind);
        let id = rt.instantiate(&wasm(V1)).unwrap();
        assert!(rt.set_input(id, "in", 5.0));
        rt.update(id, 0.016).unwrap();
        assert_eq!(rt.read_output(id, "out"), Some(6.0), "{kind:?}");

        rt.reload(id, &wasm(V2)).unwrap();
        assert_eq!(
            rt.read_output(id, "out"),
            Some(6.0),
            "outputs migrate across reload ({kind:?})"
        );
        rt.update(id, 0.016).unwrap();
        assert_eq!(
            rt.read_output(id, "out"),
            Some(105.0),
            "input kept ({kind:?})"
        );
    }
}

#[test]
fn a_broken_module_leaves_the_old_one_running() {
    for kind in backends() {
        let mut rt = runtime(kind);
        let id = rt.instantiate(&wasm(V1)).unwrap();
        rt.set_input(id, "in", 5.0);
        rt.update(id, 0.016).unwrap();

        let err = rt.reload(id, &[1, 2, 3]).unwrap_err();
        assert!(matches!(err, ScriptError::Compile(_)), "{kind:?}: {err:?}");

        rt.update(id, 0.016).unwrap();
        assert_eq!(
            rt.read_output(id, "out"),
            Some(6.0),
            "old module kept ({kind:?})"
        );
    }
}

#[test]
fn a_module_without_on_update_is_rejected_and_the_old_one_stays() {
    for kind in backends() {
        let mut rt = runtime(kind);
        let id = rt.instantiate(&wasm(V1)).unwrap();
        rt.set_input(id, "in", 5.0);

        let err = rt.reload(id, &wasm(NO_UPDATE)).unwrap_err();
        assert!(
            matches!(err, ScriptError::MissingExport(_)),
            "{kind:?}: {err:?}"
        );

        rt.update(id, 0.016).unwrap();
        assert_eq!(
            rt.read_output(id, "out"),
            Some(6.0),
            "old module kept ({kind:?})"
        );
    }
}

#[test]
fn reload_revives_a_trapped_instance() {
    for kind in backends() {
        let mut rt = runtime(kind);
        let id = rt.instantiate(&wasm(TRAPS)).unwrap();
        let err = rt.update(id, 0.016).unwrap_err();
        assert!(matches!(err, ScriptError::Trap(_)), "{kind:?}: {err:?}");
        assert!(rt.is_disabled(id), "{kind:?}");

        rt.reload(id, &wasm(V1)).unwrap();
        assert!(!rt.is_disabled(id), "{kind:?}");
        rt.update(id, 0.016).unwrap();
        assert_eq!(
            rt.read_output(id, "out"),
            Some(1.0),
            "input defaults to 0 ({kind:?})"
        );
    }
}

#[test]
fn reload_of_an_unknown_instance_is_an_error() {
    for kind in backends() {
        let mut rt = runtime(kind);
        let err = rt.reload(InstanceId::from_raw(9, 0), &wasm(V1)).unwrap_err();
        assert!(matches!(err, ScriptError::Disabled), "{kind:?}: {err:?}");
    }
}

#[test]
fn reload_carries_queued_events_and_commands() {
    for kind in backends() {
        let mut rt = runtime(kind);
        let id = rt.instantiate(&wasm(EMITS)).unwrap();
        rt.update(id, 0.016).unwrap();

        rt.reload(id, &wasm(V1)).unwrap();
        let events = rt.take_events(id);
        assert_eq!(events.len(), 1, "{kind:?}");
        assert_eq!(events[0].name, "done", "{kind:?}");
        assert_eq!(events[0].value, 1.0, "{kind:?}");
        let commands = rt.take_commands(id);
        assert_eq!(commands.len(), 1, "{kind:?}");
        assert_eq!(commands[0].name, "cmd", "{kind:?}");
        assert_eq!(commands[0].args, [1.0, 2.0, 3.0], "{kind:?}");
    }
}

/// A flat ground at y = 0 that logs the rays it received into a shared cell,
/// so the test can observe the very same `Box` after it migrates.
#[derive(Default)]
struct Ground {
    calls: Rc<RefCell<Vec<([f32; 3], [f32; 3], f32)>>>,
}

impl WorldQueries for Ground {
    fn raycast(&mut self, origin: [f32; 3], direction: [f32; 3], max_distance: f32) -> Option<f32> {
        self.calls
            .borrow_mut()
            .push((origin, direction, max_distance));
        if direction[1] >= 0.0 || origin[1] <= 0.0 {
            return None;
        }
        let distance = origin[1] / -direction[1];
        (distance <= max_distance).then_some(distance)
    }
}

/// Casts a ray from (0, 2, 0) straight down into output `hit`, and queues
/// one `done` event per update.
const DOWN_RAY_EMITS: &str = r#"
(module
  (import "env" "raycast" (func $ray (param f32 f32 f32 f32 f32 f32 f32) (result f32)))
  (import "env" "set_f32" (func $set (param i32 i32 f32)))
  (import "env" "emit_event" (func $e (param i32 i32 f32)))
  (memory (export "memory") 1)
  (data (i32.const 0) "hit")
  (data (i32.const 16) "done")
  (func (export "on_update") (param f32)
    (call $set (i32.const 0) (i32.const 3)
      (call $ray (f32.const 0) (f32.const 2) (f32.const 0)
                 (f32.const 0) (f32.const -1) (f32.const 0)
                 (f32.const 10)))
    (call $e (i32.const 16) (i32.const 4) (f32.const 1))))
"#;

#[test]
fn reload_keeps_the_installed_world_queries() {
    for kind in backends() {
        let mut rt = runtime(kind);
        let id = rt.instantiate(&wasm(DOWN_RAY_EMITS)).unwrap();
        let ground = Ground::default();
        let calls = ground.calls.clone();
        assert!(rt.set_world_queries(id, Box::new(ground)));
        rt.update(id, 0.016).unwrap();
        assert_eq!(rt.read_output(id, "hit"), Some(2.0), "{kind:?}");
        assert_eq!(calls.borrow().len(), 1, "{kind:?}");

        // No set_world_queries after reload: the migrated Box must answer.
        rt.reload(id, &wasm(DOWN_RAY_EMITS)).unwrap();
        rt.update(id, 0.016).unwrap();
        assert_eq!(
            rt.read_output(id, "hit"),
            Some(2.0),
            "world survived reload ({kind:?})"
        );
        assert_eq!(calls.borrow().len(), 2, "same world instance ({kind:?})");
    }
}

#[test]
fn a_failed_reload_keeps_queued_events_and_the_world() {
    for kind in backends() {
        let mut rt = runtime(kind);
        let id = rt.instantiate(&wasm(DOWN_RAY_EMITS)).unwrap();
        assert!(rt.set_world_queries(id, Box::new(Ground::default())));
        rt.update(id, 0.016).unwrap();
        assert_eq!(rt.read_output(id, "hit"), Some(2.0), "{kind:?}");

        let err = rt.reload(id, &[1, 2, 3]).unwrap_err();
        assert!(matches!(err, ScriptError::Compile(_)), "{kind:?}: {err:?}");

        // Nothing was drained by the failed attempt.
        let events = rt.take_events(id);
        assert_eq!(events.len(), 1, "queued event intact ({kind:?})");
        assert_eq!(events[0].name, "done", "{kind:?}");
        rt.update(id, 0.016).unwrap();
        assert_eq!(
            rt.read_output(id, "hit"),
            Some(2.0),
            "world intact after failed reload ({kind:?})"
        );
    }
}
