//! Resolution and version-pinned execution of external offline tools (F9-06, F9-11).
//!
//! A tool is found via its `REDOX_*_BIN` override or on `PATH`; its `--version` output must
//! contain the pinned version substring unless `REDOX_EXTERNAL_TOOLS_UNPINNED=1` is set
//! (CI apt packages lag the pin; the override is explicit there, never silent).

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// One pinnable external tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ToolSpec {
    /// Environment variable overriding the binary path.
    pub env_var: &'static str,
    /// Program name looked up on `PATH`.
    pub name: &'static str,
    /// Substring the `--version` output must contain.
    pub pinned_version: &'static str,
}

/// `spirv-val` of SPIRV-Tools v2026.4.
pub const SPIRV_VAL: ToolSpec = ToolSpec {
    env_var: "REDOX_SPIRV_VAL_BIN",
    name: "spirv-val",
    pinned_version: "v2026.4",
};

/// `spirv-opt` of SPIRV-Tools v2026.4.
pub const SPIRV_OPT: ToolSpec = ToolSpec {
    env_var: "REDOX_SPIRV_OPT_BIN",
    name: "spirv-opt",
    pinned_version: "v2026.4",
};

/// KTX-Software `ktx` v4.4.2 (Linux x86_64 tarball SHA1
/// `c6b08c817f8c8dd299deccae4f2fbb8d55e9acd2`; the CLI is used as an external tool only,
/// libktx is never linked).
pub const KTX: ToolSpec = ToolSpec {
    env_var: "REDOX_KTX_BIN",
    name: "ktx",
    pinned_version: "v4.4.2",
};

/// Resolves the binary path for `spec`: the env override when set and non-empty, else the
/// program name (resolved through `PATH` by the OS at spawn time).
pub fn resolve_tool(spec: &ToolSpec) -> PathBuf {
    match std::env::var_os(spec.env_var) {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => PathBuf::from(spec.name),
    }
}

/// First line of `tool --version` (stdout, falling back to stderr), or `None` when the tool
/// cannot be run at all.
pub fn tool_version(path: &Path) -> Option<String> {
    let output = Command::new(path).arg("--version").output().ok()?;
    let text = if output.stdout.is_empty() {
        String::from_utf8_lossy(&output.stderr)
    } else {
        String::from_utf8_lossy(&output.stdout)
    };
    text.lines().next().map(str::to_owned)
}

/// Resolves `spec` and verifies its version against the pin.
pub fn check_tool(spec: &ToolSpec) -> Result<PathBuf, String> {
    let path = resolve_tool(spec);
    let version = tool_version(&path).ok_or_else(|| {
        format!(
            "external tool `{}` not found at {} (set {} or install it)",
            spec.name,
            path.display(),
            spec.env_var
        )
    })?;
    if !version.contains(spec.pinned_version)
        && std::env::var_os("REDOX_EXTERNAL_TOOLS_UNPINNED").is_none()
    {
        return Err(format!(
            "external tool {} version `{version}` does not match pinned {} \
             (set REDOX_EXTERNAL_TOOLS_UNPINNED=1 to allow)",
            spec.name, spec.pinned_version
        ));
    }
    Ok(path)
}

/// Runs `path` with `args`, returning the captured output (exit status is the caller's to judge).
pub fn run_tool(path: &Path, args: &[&str]) -> Result<Output, String> {
    Command::new(path)
        .args(args)
        .output()
        .map_err(|e| format!("cannot run {}: {e}", path.display()))
}

/// Combined stdout+stderr of a finished tool run, lossy UTF-8.
pub fn output_text(output: &Output) -> String {
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    text
}
