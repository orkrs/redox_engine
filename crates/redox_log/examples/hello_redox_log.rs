//! Hello example for `redox_log` (F14-01).
//!
//! Run: `cargo run -p redox_log --example hello_redox_log --release`

#![allow(clippy::unwrap_used)]

fn main() {
    let dir = std::env::temp_dir().join(format!("redox_hello_log_{}", std::process::id()));
    let guard = redox_log::init(
        redox_log::Config::new("hello", &dir)
            .with_filter("info")
            .with_mirror_stderr(false),
    )
    .unwrap();
    log::info!("hello from redox_log");
    log::warn!("second line");
    let stats = redox_log::stats().unwrap();
    println!(
        "queued = {} ring_seq = {}",
        stats.queue_depth, stats.ring_sequence
    );
    drop(guard); // clean exit: ring removed, log file kept
    let names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    println!("run files: {names:?}");
    let _ = std::fs::remove_dir_all(&dir);
}
