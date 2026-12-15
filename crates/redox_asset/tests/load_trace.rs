//! Load tracing (F9-04): counters and filtered caller stacks on a real `AssetManager`.

#![allow(clippy::unwrap_used)]

use std::path::PathBuf;
use std::time::{Duration, Instant};

use redox_asset::testing::Ktx2Builder;
use redox_asset::{AssetManager, AssetStatus, Ktx2Texture, TextureFormat};
use redox_ecs::World;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("redox_trace_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write_texture(dir: &TempDir, name: &str) {
    let bytes = Ktx2Builder::new(TextureFormat::Bc7Unorm, 17, 9).build();
    std::fs::write(dir.0.join(name), bytes).unwrap();
}

fn pump_until(mgr: &mut AssetManager, world: &mut World, done: impl Fn(&AssetManager) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done(mgr) {
        assert!(Instant::now() < deadline, "timed out waiting for loads");
        mgr.update(world);
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn tracing_counts_loads_and_retains_the_caller_stack() {
    let dir = TempDir::new("on");
    write_texture(&dir, "tex.ktx2");
    let mut mgr = AssetManager::new(dir.0.clone());
    let mut world = World::new();
    mgr.enable_load_tracing(true);
    assert!(mgr.load_tracing_enabled());

    let handle = mgr.load_async::<Ktx2Texture>("tex.ktx2").unwrap();
    pump_until(&mut mgr, &mut world, |m| {
        m.status(handle) == AssetStatus::Ready
    });

    assert_eq!(mgr.total_loaded(), 1);
    assert_eq!(mgr.current_loaded(), 1);
    let snapshot = mgr.load_snapshot();
    assert_eq!(snapshot.total_loaded, 1);
    assert_eq!(snapshot.current_loaded, 1);
    assert_eq!(snapshot.traces.len(), 1);
    let trace = &snapshot.traces[0];
    assert_eq!(trace.path, PathBuf::from("tex.ktx2"));
    assert!(
        trace
            .stack
            .iter()
            .all(|frame| !frame.contains("redox_asset")),
        "engine frames filtered out: {:?}",
        trace.stack
    );
    assert!(
        trace.stack.iter().any(|frame| frame.contains("load_trace")),
        "the test caller survives filtering: {:?}",
        trace.stack
    );

    assert!(mgr.release(handle));
    assert_eq!(mgr.current_loaded(), 0);
    assert!(
        mgr.load_snapshot().traces.is_empty(),
        "unload removes the trace"
    );
}

#[test]
fn tracing_disabled_counts_without_stacks_and_failures_do_not_count() {
    let dir = TempDir::new("off");
    write_texture(&dir, "tex.ktx2");
    let mut mgr = AssetManager::new(dir.0.clone());
    let mut world = World::new();

    let handle = mgr.load_async::<Ktx2Texture>("tex.ktx2").unwrap();
    pump_until(&mut mgr, &mut world, |m| {
        m.status(handle) == AssetStatus::Ready
    });
    assert_eq!(mgr.total_loaded(), 1, "counters run while tracing is off");
    assert!(mgr.load_snapshot().traces.is_empty());

    mgr.enable_load_tracing(true);
    let missing = mgr.load_async::<Ktx2Texture>("missing.ktx2").unwrap();
    pump_until(&mut mgr, &mut world, |m| {
        m.status(missing) == AssetStatus::Failed
    });
    assert_eq!(mgr.total_loaded(), 1, "a failed load does not count");
    assert_eq!(mgr.current_loaded(), 1);
    assert!(
        mgr.load_snapshot().traces.is_empty(),
        "failed traces are discarded"
    );
}
