//! Optional load tracing (F9-04): total/current counters and the filtered caller stack of
//! each load, captured at the request site on the calling thread (workers would only see
//! queue frames). Disabled by default; enabling it retains stacks, disabling clears them
//! but keeps the counters. Editor panels consume [`LoadSnapshot`] DTOs.
//!
//! Note: an editor diagnostics panel needs an `AssetManager` owner in the editor, which does
//! not exist yet (the editor loads textures whole through `RenderHost`); the tracing core
//! and its tests land here first.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use crate::handle::AssetId;

/// Where one load was requested from: asset id, requested path and the filtered stack.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadTrace {
    /// Asset that was loading.
    pub id: AssetId,
    /// Path as requested by the caller.
    pub path: PathBuf,
    /// Friendly caller frames, innermost first (engine-internal frames removed).
    pub stack: Vec<String>,
}

/// Diagnostics snapshot for UI rendering.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LoadSnapshot {
    /// Loads completed since tracing counters started (reloads count again).
    pub total_loaded: u64,
    /// Assets currently counted as loaded (reloads do not double-count).
    pub current_loaded: u64,
    /// Traces of loaded assets, sorted by path.
    pub traces: Vec<LoadTrace>,
}

/// Mutable tracing state owned by the asset manager.
#[derive(Debug, Default)]
pub struct LoadDiagnostics {
    enabled: bool,
    total_loaded: u64,
    current_loaded: u64,
    counted: HashSet<AssetId>,
    pending: HashMap<AssetId, LoadTrace>,
    traced: HashMap<AssetId, LoadTrace>,
}

impl LoadDiagnostics {
    /// Creates disabled diagnostics with zeroed counters.
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether stack capture is on.
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Turns capture on or off. Turning off clears retained stacks; counters keep running.
    pub fn set_enabled(&mut self, on: bool) {
        self.enabled = on;
        if !on {
            self.pending.clear();
            self.traced.clear();
        }
    }

    /// Completed-load counter.
    pub fn total_loaded(&self) -> u64 {
        self.total_loaded
    }

    /// Currently loaded (counted, not yet unloaded) assets.
    pub fn current_loaded(&self) -> u64 {
        self.current_loaded
    }

    /// Captures the caller stack for a new load of `id` (no-op while disabled).
    pub fn capture(&mut self, id: AssetId, path: PathBuf) {
        if !self.enabled {
            return;
        }
        let stack = friendly_stack(&capture_raw(), DEFAULT_MAX_FRAMES);
        self.pending.insert(id, LoadTrace { id, path, stack });
    }

    /// A load completed: counters move, and a pending trace becomes visible.
    pub fn on_loaded(&mut self, id: AssetId) {
        self.total_loaded += 1;
        if self.counted.insert(id) {
            self.current_loaded += 1;
        }
        if let Some(trace) = self.pending.remove(&id) {
            self.traced.insert(id, trace);
        }
    }

    /// A load failed or was dropped: its pending trace is discarded, counters untouched.
    pub fn on_failed(&mut self, id: AssetId) {
        self.pending.remove(&id);
    }

    /// An asset was unloaded: counters and traces forget it.
    pub fn on_unload(&mut self, id: AssetId) {
        if self.counted.remove(&id) {
            self.current_loaded = self.current_loaded.saturating_sub(1);
        }
        self.pending.remove(&id);
        self.traced.remove(&id);
    }

    /// Snapshot for diagnostics UI.
    pub fn snapshot(&self) -> LoadSnapshot {
        let mut traces: Vec<LoadTrace> = self.traced.values().cloned().collect();
        traces.sort_by(|a, b| a.path.cmp(&b.path).then_with(|| a.id.0.cmp(&b.id.0)));
        LoadSnapshot {
            total_loaded: self.total_loaded,
            current_loaded: self.current_loaded,
            traces,
        }
    }
}

/// Caller frames kept by default.
const DEFAULT_MAX_FRAMES: usize = 5;

/// Engine-internal frames removed from friendly stacks.
const ENGINE_CRATES: [&str; 7] = [
    "redox_asset::",
    "redox_render::",
    "redox_core::",
    "redox_editor",
    "std::",
    "core::",
    "alloc::",
];

fn capture_raw() -> String {
    std::backtrace::Backtrace::force_capture().to_string()
}

/// Extracts the first `max_frames` caller frames from a raw `Backtrace` display string,
/// skipping engine-internal, `std`/`core` and address-only frames. A frame is one
/// `N: symbol` line plus its optional following `at file:line` location line.
pub fn friendly_stack(raw: &str, max_frames: usize) -> Vec<String> {
    let mut frames = Vec::new();
    let mut lines = raw.lines().peekable();
    while let Some(line) = lines.next() {
        let Some(frame) = parse_frame_line(line) else {
            continue;
        };
        let mut text = frame;
        if let Some(next) = lines.peek()
            && let Some(location) = next.trim().strip_prefix("at ")
        {
            text = format!("{text} @ {location}");
            lines.next();
        }
        if ENGINE_CRATES.iter().any(|krate| text.contains(krate)) {
            continue;
        }
        frames.push(text);
        if frames.len() >= max_frames {
            break;
        }
    }
    frames
}

/// `"   3:     0x55f0 - my_crate::func"` → `"my_crate::func"`; `None` for non-frame lines.
fn parse_frame_line(line: &str) -> Option<String> {
    let trimmed = line.trim_start();
    let (index, rest) = trimmed.split_once(':')?;
    if index.is_empty() || !index.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let symbol = rest.trim().strip_prefix('-').unwrap_or(rest.trim()).trim();
    // Address-only frames ("0x55f0...") carry no symbol to show.
    let symbol = symbol.strip_prefix("0x").map_or(symbol, |hex| {
        let name = hex.trim_start_matches(|c: char| c.is_ascii_hexdigit());
        name.trim_start_matches(" - ").trim()
    });
    (!symbol.is_empty()).then(|| symbol.to_string())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
   0:     0x5555 - redox_asset::trace::capture_raw
             at ./src/trace.rs:10:3
   1:     0x5560 - redox_asset::manager::AssetManager::load_async_with_priority
             at ./src/manager.rs:404:9
   2:     0x5570 - my_game::spawn_player
             at ./src/main.rs:42:5
   3:     0x5580 - std::panicking::begin_panic_handler
   4:     0x5590 - core::ops::function::FnOnce::call_once
   5:     0x55a0 - my_game::main
             at ./src/main.rs:10:1
";

    #[test]
    fn friendly_stack_keeps_callers_and_drops_engine_frames() {
        let frames = friendly_stack(SAMPLE, 5);
        assert_eq!(frames.len(), 2, "{frames:?}");
        assert!(frames[0].starts_with("my_game::spawn_player"), "{frames:?}");
        assert!(frames[0].contains("main.rs:42:5"), "{frames:?}");
        assert!(frames[1].starts_with("my_game::main"), "{frames:?}");
    }

    #[test]
    fn friendly_stack_honors_the_frame_cap_and_garbage_input() {
        assert_eq!(friendly_stack(SAMPLE, 1).len(), 1);
        assert!(friendly_stack("", 5).is_empty());
        assert!(friendly_stack("not a backtrace\nat all", 5).is_empty());
    }

    #[test]
    fn counters_follow_load_reload_and_unload() {
        let mut diag = LoadDiagnostics::new();
        let a = AssetId::next();
        let b = AssetId::next();
        diag.on_loaded(a);
        diag.on_loaded(a); // reload of the same asset: total moves, current does not
        diag.on_loaded(b);
        assert_eq!((diag.total_loaded(), diag.current_loaded()), (3, 2));
        diag.on_failed(AssetId::next());
        diag.on_unload(a);
        assert_eq!((diag.total_loaded(), diag.current_loaded()), (3, 1));
        diag.on_unload(a); // double unload cannot go negative
        assert_eq!(diag.current_loaded(), 1);
    }

    #[test]
    fn disabling_tracing_clears_stacks_but_keeps_counters() {
        let mut diag = LoadDiagnostics::new();
        diag.set_enabled(true);
        let id = AssetId::next();
        diag.capture(id, PathBuf::from("tex/a.ktx2"));
        diag.on_loaded(id);
        assert_eq!(diag.snapshot().traces.len(), 1);
        diag.set_enabled(false);
        assert!(diag.snapshot().traces.is_empty());
        assert_eq!(diag.total_loaded(), 1);
        assert_eq!(diag.current_loaded(), 1);
    }
}
