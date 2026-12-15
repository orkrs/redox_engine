//! Acceptance test (F12-03): a panicking run leaves a readable
//! `previous-crash.log` on the next startup, and a clean run removes its ring.
//!
//! The crash/clean children are this same test binary re-executed with an env
//! switch (the autosave-test precedent): a real process must die for the
//! ring-preservation path to mean anything. `child_entry` is a no-op pass
//! when the switch is absent.

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::Command;

fn test_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("redox_crashtail_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn child_config() -> redox_log::Config {
    let dir = std::env::var("REDOX_LOG_TEST_DIR").expect("child dir env");
    redox_log::Config::new("crashtest", dir)
        .with_filter("info")
        .with_mirror_stderr(false)
}

#[test]
fn child_entry() {
    match std::env::var("REDOX_LOG_TEST_CHILD").as_deref() {
        Ok("crash") => {
            let _guard = redox_log::init(child_config()).expect("init");
            log::info!("before-crash marker");
            panic!("simulated crash for crash-tail test");
        }
        Ok("clean") => {
            let guard = redox_log::init(child_config()).expect("init");
            log::info!("clean-run marker");
            drop(guard); // clean exit: drains, invalidates, removes the ring
        }
        _ => {}
    }
}

fn run_child(mode: &str, dir: &Path) -> std::process::ExitStatus {
    Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "child_entry", "--nocapture", "--test-threads=1"])
        .env("REDOX_LOG_TEST_CHILD", mode)
        .env("REDOX_LOG_TEST_DIR", dir)
        .env_remove("RUST_LOG")
        .env_remove("REDOX_LOG")
        .env_remove("REDOX_LOG_DIR")
        .status()
        .unwrap()
}

fn dir_entries(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .collect()
}

#[test]
fn crash_tail_recovers_previous_crash_log_on_next_startup() {
    let dir = test_dir("acceptance");

    let crashed = run_child("crash", &dir);
    assert!(!crashed.success(), "the crash child must die non-zero");

    let cleaned = run_child("clean", &dir);
    assert!(cleaned.success(), "the clean child must exit zero");

    let names = dir_entries(&dir);
    let crash_tails: Vec<&String> = names
        .iter()
        .filter(|n| n.ends_with(".previous-crash.log"))
        .collect();
    assert_eq!(
        crash_tails.len(),
        1,
        "exactly one recovered tail: {names:?}"
    );
    let body = std::fs::read_to_string(dir.join(crash_tails[0])).unwrap();
    assert!(
        body.contains("before-crash marker"),
        "tail keeps the last log:\n{body}"
    );
    assert!(
        body.contains("PANIC simulated crash"),
        "tail keeps the panic:\n{body}"
    );

    assert!(
        !names.iter().any(|n| n.ends_with(".log.ring")),
        "no ring survives recovery + clean exit: {names:?}"
    );
    let mut all_logs = String::new();
    for name in names
        .iter()
        .filter(|n| n.ends_with(".log") && !n.ends_with(".previous-crash.log"))
    {
        all_logs.push_str(&std::fs::read_to_string(dir.join(name)).unwrap_or_default());
    }
    assert!(all_logs.contains("clean-run marker"), "{all_logs}");

    let _ = std::fs::remove_dir_all(&dir);
}
