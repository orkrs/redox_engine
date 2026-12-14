//! F5-07: the `--bench` report carries real measured samples (never the
//! old dummy formula), whichever path executed (GPU or labeled CPU-only).

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_project(test: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let root =
        std::env::temp_dir().join(format!("redox_bench_{test}_{}_{nanos}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    redox_editor_core::project::ProjectContext::create(
        &root,
        "BenchSample",
        redox_editor_core::project_template::ProjectTemplate::ThreeDStarter,
    )
    .expect("sample project created");
    root
}

fn run_bench(root: &std::path::Path, frames: u32, out: &std::path::Path) -> serde_json::Value {
    let output = Command::new(env!("CARGO_BIN_EXE_redox_editor"))
        .args([
            "--bench",
            root.to_str().expect("utf8 path"),
            "--frames",
            &frames.to_string(),
            "--out",
            out.to_str().expect("utf8 path"),
        ])
        .output()
        .expect("editor binary runs");
    assert!(
        output.status.success(),
        "bench failed: status={:?} stderr={}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    let text = fs::read_to_string(out).expect("report written");
    serde_json::from_str(&text).expect("report parses as JSON")
}

#[test]
fn bench_report_has_real_measured_samples() {
    let root = temp_project("real");
    let out = root.join("report.json");
    let report = run_bench(&root, 15, &out);

    let samples = report["samples"].as_array().expect("samples array");
    assert_eq!(samples.len(), 15);
    let times: Vec<f64> = samples
        .iter()
        .map(|s| s["frame_ms"].as_f64().expect("frame_ms number"))
        .collect();
    assert!(
        times.iter().all(|t| *t > 0.0),
        "every sample measured: {times:?}"
    );
    // Real measurements jitter; the removed dummy formula was a perfect ramp.
    let distinct: std::collections::HashSet<String> =
        times.iter().map(|t| format!("{t:.3}")).collect();
    assert!(
        distinct.len() > 3,
        "samples look synthetic (dummy ramp): {times:?}"
    );
    let median = report["median_ms"].as_f64().expect("median_ms present");
    assert!(median > 0.0);
    let gpu_name = report["meta"]["gpu_name"].as_str().expect("gpu_name");
    assert_ne!(
        gpu_name, "n/a",
        "metadata must name the device or the cpu-only mode"
    );
    let _ = fs::remove_dir_all(&root);
}

/// F5-07 acceptance tolerance: two runs' medians agree within 5%. Ignored by
/// default (shared-CI jitter); run manually on the reference machine.
#[test]
#[ignore = "bench tolerance: coordinator hardware"]
fn bench_two_runs_agree_within_five_percent() {
    let root = temp_project("tolerance");
    let first = run_bench(&root, 120, &root.join("r1.json"));
    let second = run_bench(&root, 120, &root.join("r2.json"));
    let a = first["median_ms"].as_f64().expect("median 1");
    let b = second["median_ms"].as_f64().expect("median 2");
    let drift = (a - b).abs() / ((a + b) * 0.5);
    assert!(
        drift <= 0.05,
        "medians drifted beyond 5%: {a} vs {b} ({:.1}%)",
        drift * 100.0
    );
    let _ = fs::remove_dir_all(&root);
}
