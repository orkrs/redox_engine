//! F6-02: named input actions for scripts — level persists, pressed/released
//! edges are one-call pulses, unknown actions read as zero, and the imports
//! are gated by `ApiPermissions::input_actions` (v1_only fails to link).

#![allow(clippy::unwrap_used)]

use redox_script::{ApiPermissions, ScriptActionState, ScriptConfig, ScriptError, ScriptRuntime};

const MODULE: &str = r#"
(module
  (import "env" "input_action" (func $act (param i32 i32) (result f32)))
  (import "env" "input_pressed" (func $press (param i32 i32) (result i32)))
  (import "env" "input_released" (func $rel (param i32 i32) (result i32)))
  (import "env" "set_f32" (func $set (param i32 i32 f32)))
  (memory (export "memory") 1)
  (data (i32.const 100) "move")
  (data (i32.const 120) "jump")
  (data (i32.const 140) "out_move")
  (data (i32.const 160) "out_press")
  (data (i32.const 180) "out_rel")
  (data (i32.const 200) "out_unknown")
  (data (i32.const 220) "nope")
  (func (export "on_update") (param f32)
    (call $set (i32.const 140) (i32.const 8) (call $act (i32.const 100) (i32.const 4)))
    (call $set (i32.const 160) (i32.const 9) (f32.convert_i32_s (call $press (i32.const 120) (i32.const 4))))
    (call $set (i32.const 180) (i32.const 7) (f32.convert_i32_s (call $rel (i32.const 120) (i32.const 4))))
    (call $set (i32.const 200) (i32.const 11) (call $act (i32.const 220) (i32.const 4)))
  )
)
"#;

fn wasm() -> Vec<u8> {
    wat::parse_str(MODULE).expect("valid wat")
}

#[test]
fn action_edges_are_pulses_and_levels_persist() {
    let mut rt = ScriptRuntime::new(ScriptConfig::default());
    let id = rt.instantiate(&wasm()).unwrap();

    // Unknown actions read as zero/false before anything is set.
    rt.update(id, 1.0 / 60.0).unwrap();
    assert_eq!(rt.read_output(id, "out_move"), Some(0.0));
    assert_eq!(rt.read_output(id, "out_press"), Some(0.0));
    assert_eq!(rt.read_output(id, "out_unknown"), Some(0.0));

    // Press edge + analog level: visible to exactly this update.
    assert!(rt.set_action_state(
        id,
        "move",
        ScriptActionState {
            value: 0.75,
            pressed: false,
            released: false,
        },
    ));
    assert!(rt.set_action_state(
        id,
        "jump",
        ScriptActionState {
            value: 1.0,
            pressed: true,
            released: false,
        },
    ));
    rt.update(id, 1.0 / 60.0).unwrap();
    assert_eq!(rt.read_output(id, "out_move"), Some(0.75));
    assert_eq!(rt.read_output(id, "out_press"), Some(1.0));
    assert_eq!(rt.read_output(id, "out_rel"), Some(0.0));

    // Next update without re-setting: edge consumed, level persists.
    rt.update(id, 1.0 / 60.0).unwrap();
    assert_eq!(rt.read_output(id, "out_move"), Some(0.75), "level persists");
    assert_eq!(
        rt.read_output(id, "out_press"),
        Some(0.0),
        "edge was a pulse"
    );

    // Release edge behaves symmetrically.
    assert!(rt.set_action_state(
        id,
        "jump",
        ScriptActionState {
            value: 0.0,
            pressed: false,
            released: true,
        },
    ));
    rt.update(id, 1.0 / 60.0).unwrap();
    assert_eq!(rt.read_output(id, "out_rel"), Some(1.0));
    rt.update(id, 1.0 / 60.0).unwrap();
    assert_eq!(
        rt.read_output(id, "out_rel"),
        Some(0.0),
        "release was a pulse"
    );

    // Batch setter + unknown instance.
    assert!(rt.set_action_states(
        id,
        [
            (
                "move",
                ScriptActionState {
                    value: -1.0,
                    pressed: false,
                    released: false,
                },
            ),
            (
                "jump",
                ScriptActionState {
                    value: 1.0,
                    pressed: true,
                    released: false,
                },
            ),
        ]
    ));
    rt.update(id, 1.0 / 60.0).unwrap();
    assert_eq!(rt.read_output(id, "out_move"), Some(-1.0));
    assert_eq!(rt.read_output(id, "out_press"), Some(1.0));
    assert!(!rt.set_action_state(
        redox_script::InstanceId::from_raw(9999, 0),
        "move",
        ScriptActionState::default(),
    ));
}

#[test]
fn v1_only_permissions_reject_action_imports_at_link() {
    let mut rt = ScriptRuntime::new(ScriptConfig {
        api: ApiPermissions::v1_only(),
        ..ScriptConfig::default()
    });
    let err = rt
        .instantiate(&wasm())
        .expect_err("v1_only must not link action imports");
    assert!(
        matches!(err, ScriptError::Link(_)),
        "expected a link error, got {err:?}"
    );
}
