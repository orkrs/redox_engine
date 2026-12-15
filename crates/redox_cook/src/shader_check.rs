//! `shader-check`: external SPIR-V through `spirv-val`, `spirv-opt`, `spirv-val` again and
//! naga (F9-11). The engine itself still ships WGSL only; this gate exists so externally
//! produced SPIR-V (and future slang/glslang output) is validated offline and in CI.
//!
//! The SPIRV-Cross reflection oracle sub-item is blocked on a pinned prebuilt binary; until
//! it lands, spirv-val + spirv-opt + naga are the gate (naga reflection is in
//! `redox_render::renderer::reflection` for later comparison).

use std::path::{Path, PathBuf};

use crate::external;

/// Options of the `shader-check` command.
#[derive(Debug, PartialEq, Eq)]
pub struct ShaderCheckJob {
    /// External SPIR-V files to gate.
    pub inputs: Vec<PathBuf>,
}

/// Validates SPIR-V bytes with naga's SPIR-V front end plus the full validator.
pub fn validate_spirv_naga(bytes: &[u8]) -> Result<(), String> {
    let module = naga::front::spv::parse_u8_slice(bytes, &Default::default())
        .map_err(|e| format!("naga SPIR-V parse: {e}"))?;
    let mut validator = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    );
    validator
        .validate(&module)
        .map_err(|e| format!("naga validation: {e}"))?;
    Ok(())
}

/// Runs the whole gate over every input; returns how many files were checked.
pub fn run_shader_check(job: &ShaderCheckJob) -> Result<usize, String> {
    let val = external::check_tool(&external::SPIRV_VAL)?;
    let opt = external::check_tool(&external::SPIRV_OPT)?;
    for (index, input) in job.inputs.iter().enumerate() {
        check_one(&val, &opt, input, index)?;
    }
    Ok(job.inputs.len())
}

fn check_one(val: &Path, opt: &Path, input: &Path, index: usize) -> Result<(), String> {
    if let Some(ext) = input.extension().and_then(|e| e.to_str()) {
        let ext = ext.to_ascii_lowercase();
        if matches!(
            ext.as_str(),
            "slang" | "glsl" | "vert" | "frag" | "comp" | "geom"
        ) {
            return Err(format!(
                "{}: {ext} sources are not gated yet (no pinned compiler in this gate); \
                 pass compiled external SPIR-V (.spv)",
                input.display()
            ));
        }
    }
    let bytes =
        std::fs::read(input).map_err(|e| format!("cannot read {}: {e}", input.display()))?;
    validate_spirv_naga(&bytes).map_err(|e| format!("{}: {e}", input.display()))?;
    run_checked(
        val,
        &[&input.to_string_lossy()],
        &format!("spirv-val {}", input.display()),
    )?;

    let tmp = std::env::temp_dir().join(format!(
        "redox_shader_check_{}_{}.spv",
        std::process::id(),
        index
    ));
    let result = (|| {
        run_checked(
            opt,
            &["-O", &input.to_string_lossy(), "-o", &tmp.to_string_lossy()],
            &format!("spirv-opt {}", input.display()),
        )?;
        run_checked(
            val,
            &[&tmp.to_string_lossy()],
            &format!("spirv-val (optimized) {}", input.display()),
        )?;
        let optimized = std::fs::read(&tmp)
            .map_err(|e| format!("cannot read optimized {}: {e}", tmp.display()))?;
        validate_spirv_naga(&optimized).map_err(|e| format!("{} (optimized): {e}", input.display()))
    })();
    let _ = std::fs::remove_file(&tmp);
    result
}

fn run_checked(tool: &Path, args: &[&str], label: &str) -> Result<(), String> {
    let output = external::run_tool(tool, args)?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "{label} failed ({}): {}",
            output.status,
            external::output_text(&output).trim()
        ))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn garbage_bytes_fail_naga_validation() {
        assert!(validate_spirv_naga(b"not spirv at all").is_err());
        assert!(validate_spirv_naga(&[]).is_err());
    }

    #[test]
    fn glsl_sources_are_rejected_with_a_clear_message() {
        let job = ShaderCheckJob {
            inputs: vec![PathBuf::from("effect.frag")],
        };
        // The gate refuses by extension before touching external tools when they are
        // present; without tools the error is about the missing tool instead — either
        // way it must not silently pass.
        match run_shader_check(&job) {
            Ok(_) => panic!("a .frag input must never pass the SPIR-V gate"),
            Err(e) => assert!(
                e.contains("not gated") || e.contains("spirv-val"),
                "unexpected error: {e}"
            ),
        }
    }
}
