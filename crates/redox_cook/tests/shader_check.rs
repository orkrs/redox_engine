//! `shader-check` gate (F9-11): the committed fixture passes val+opt+naga when the pinned
//! tools are present; garbage SPIR-V fails. Skipped when spirv-val is unavailable.

#![allow(clippy::unwrap_used)]

use std::path::PathBuf;

use redox_cook::external;
use redox_cook::shader_check::{ShaderCheckJob, run_shader_check, validate_spirv_naga};

fn tools_available() -> bool {
    external::check_tool(&external::SPIRV_VAL).is_ok()
        && external::check_tool(&external::SPIRV_OPT).is_ok()
}

#[test]
fn the_committed_spirv_fixture_passes_the_gate() {
    if !tools_available() {
        eprintln!("spirv-val/spirv-opt not available or not pinned; skipping");
        return;
    }
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/tiny.frag.spv");
    let job = ShaderCheckJob {
        inputs: vec![fixture],
    };
    assert_eq!(run_shader_check(&job).unwrap(), 1);
}

#[test]
fn garbage_spirv_fails_naga_even_without_external_tools() {
    assert!(validate_spirv_naga(b"this is not spirv").is_err());
    if !tools_available() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("redox_shadercheck_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let bad = dir.join("bad.spv");
    std::fs::write(&bad, b"garbage").unwrap();
    let job = ShaderCheckJob { inputs: vec![bad] };
    assert!(run_shader_check(&job).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}
