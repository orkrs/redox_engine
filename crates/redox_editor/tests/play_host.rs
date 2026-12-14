//! F5-01/F5-08: the standalone `--play` host and `--run-sample` GPU frames,
//! exercised through the real editor binary.
//!
//! - `--play <project> --frames N` must exit 0, render headless PIE frames,
//!   and leave the start-scene file byte-identical (PIE isolation).
//! - `--run-sample <project> --frames N --screenshot FILE` must produce a
//!   non-empty PNG when an adapter exists (skipped silently otherwise —
//!   the binary itself reports the fallback on stderr).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_project(test: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let root =
        std::env::temp_dir().join(format!("redox_play_{test}_{}_{nanos}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    redox_editor_core::project::ProjectContext::create(
        &root,
        "PlaySample",
        redox_editor_core::project_template::ProjectTemplate::ThreeDStarter,
    )
    .expect("sample project created");
    root
}

fn start_scene_bytes(root: &Path) -> Vec<u8> {
    let project = redox_editor_core::project::ProjectContext::open(root).expect("project opens");
    let scene = project.start_scene_path().expect("start scene configured");
    fs::read(&scene).expect("scene readable")
}

fn editor_bin() -> &'static str {
    env!("CARGO_BIN_EXE_redox_editor")
}

#[test]
fn play_host_headless_frames_leave_scene_file_untouched() {
    let root = temp_project("play");
    let before = start_scene_bytes(&root);

    let output = Command::new(editor_bin())
        .args(["--play", root.to_str().expect("utf8 path"), "--frames", "5"])
        .output()
        .expect("editor binary runs");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "play host failed: status={:?}\nstdout={stdout}\nstderr={stderr}",
        output.status
    );
    assert!(
        stdout.contains("[play] finished"),
        "expected play completion line, got stdout={stdout} stderr={stderr}"
    );

    let after = start_scene_bytes(&root);
    assert_eq!(before, after, "PIE must never write the scene file");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn run_sample_renders_frames_and_screenshot() {
    let root = temp_project("sample");
    let shot = root.join("shot.png");

    let output = Command::new(editor_bin())
        .args([
            "--run-sample",
            root.to_str().expect("utf8 path"),
            "--frames",
            "2",
            "--screenshot",
            shot.to_str().expect("utf8 path"),
        ])
        .output()
        .expect("editor binary runs");
    assert!(
        output.status.success(),
        "run-sample failed: status={:?} stderr={}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    // With an adapter the screenshot must exist and be a real PNG; without
    // one the binary exits 0 load-only (documented fallback) and writes none.
    if shot.exists() {
        let bytes = fs::read(&shot).expect("screenshot readable");
        assert!(
            bytes.len() > 1000,
            "screenshot suspiciously small: {} bytes",
            bytes.len()
        );
        assert_eq!(&bytes[1..4], b"PNG", "screenshot is not a PNG");
    }
    let _ = fs::remove_dir_all(&root);
}
