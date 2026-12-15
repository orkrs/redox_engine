//! Hello example for `redox_editor_debugger` (F14-01).
//!
//! Run: `cargo run -p redox_editor_debugger --example hello_redox_editor_debugger --release`

#![allow(clippy::unwrap_used)]

use redox_editor_debugger::FrameProfiler;

fn main() {
    let mut profiler = FrameProfiler::new(120);
    for ms in [16.0, 17.5, 15.0, 33.0] {
        profiler.push_ms(ms);
    }
    println!(
        "fps = {:.0} avg = {:.2} ms",
        profiler.fps(),
        profiler.avg_ms()
    );
    println!("1% low = {:.0} fps", profiler.one_percent_low_fps());
}
