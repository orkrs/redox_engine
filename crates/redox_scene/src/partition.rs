//! Grid world-partition with hysteresis, per-tick budget, and ECS spawn/despawn.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use redox_ecs::query::Query;
use redox_ecs::world::World;
use redox_ecs::{Changed, Entity};
use redox_math::{Quat, Transform, Vec3};

use crate::ofpa::{
    ActorRecord, WorldManifest, cell_mtime, load_cell_actors, load_manifest, save_actor,
};
use crate::{PartitionCell, SceneResult};

/// Marker on every entity spawned from a streamed cell.
#[derive(Clone, Debug)]
pub struct StreamedActor {
    /// Cell the actor was loaded from.
    pub cell: PartitionCell,
    /// Actor id from its file.
    pub id: String,
    /// Actor kind from its file.
    pub kind: String,
}

/// Per-tick limit on streaming work.
#[derive(Clone, Copy, Debug)]
pub struct StreamingBudget {
    /// Cells loaded per tick at most.
    pub max_loads: usize,
    /// Cells unloaded per tick at most.
    pub max_unloads: usize,
    /// Actors spawned per tick at most (SCENE-01): a cell count alone does
    /// not bound the work — one huge cell can cost more than ten small ones.
    /// The first cell of a tick always loads whole (progress guarantee), so a
    /// single oversized cell can exceed the budget by itself.
    pub max_actors_per_tick: usize,
}

impl Default for StreamingBudget {
    fn default() -> Self {
        Self {
            max_loads: 2,
            max_unloads: 4,
            max_actors_per_tick: 512,
        }
    }
}

/// Radii and budget of the streamer.
#[derive(Clone, Copy, Debug)]
pub struct StreamingConfig {
    /// Chebyshev radius (in cells) that must be resident.
    pub load_radius: i32,
    /// Unload only outside this radius (`>= load_radius`).
    pub unload_radius: i32,
    /// Work limits per tick.
    pub budget: StreamingBudget,
}

impl Default for StreamingConfig {
    fn default() -> Self {
        Self {
            load_radius: 1,
            unload_radius: 2,
            budget: StreamingBudget::default(),
        }
    }
}

/// What one streaming tick did.
#[derive(Clone, Debug, Default)]
pub struct StreamingReport {
    /// Cells loaded this tick.
    pub loaded: Vec<PartitionCell>,
    /// Cells unloaded this tick.
    pub unloaded: Vec<PartitionCell>,
    /// Cells reloaded because their files changed.
    pub reloaded: Vec<PartitionCell>,
    /// Cell loads that failed this tick (cell, error message). Failed cells
    /// retry with exponential backoff instead of every tick (SCENE-03).
    pub failed: Vec<(PartitionCell, String)>,
    /// Actors spawned by loads/reloads this tick.
    pub actors_loaded: usize,
    /// Number of files written back.
    pub written: usize,
}

struct LoadedCell {
    entities: Vec<Entity>,
    /// Original actor records as loaded, so writeback can preserve fields the
    /// ECS does not carry (tags) instead of recreating the record from scratch.
    records: Vec<ActorRecord>,
    /// Actor id -> row in `records`, built once at load so writeback lookup
    /// is O(1) instead of a linear scan per changed actor (SCENE-05).
    record_index: HashMap<String, usize>,
    mtime: Option<SystemTime>,
}

fn build_record_index(records: &[ActorRecord]) -> HashMap<String, usize> {
    records
        .iter()
        .enumerate()
        .map(|(i, r)| (r.id.clone(), i))
        .collect()
}

/// Runtime streamer. Call [`WorldPartition::tick`] (or [`tick_streaming`]) each frame.
pub struct WorldPartition {
    /// World root directory (empty for in-memory worlds).
    pub root: PathBuf,
    /// Manifest of the world.
    pub manifest: WorldManifest,
    /// Streaming parameters.
    pub config: StreamingConfig,
    catalog: HashSet<PartitionCell>,
    loaded: HashMap<PartitionCell, LoadedCell>,
    /// In-memory cells used when no OFPA tree is present (tests / generated).
    memory: HashMap<PartitionCell, Vec<ActorRecord>>,
    // Reused per-tick scratch (SCENE-02): the wanted set is rebuilt only when
    // the viewer cell or the catalog changes.
    scratch_want: HashSet<PartitionCell>,
    scratch_to_load: Vec<PartitionCell>,
    scratch_to_unload: Vec<PartitionCell>,
    last_viewer_cell: Option<PartitionCell>,
    catalog_dirty: bool,
    /// Monotonic tick counter for load-failure backoff (SCENE-03).
    frame: u64,
    /// Per-cell consecutive load failures: (attempts, frame to retry at).
    load_failures: HashMap<PartitionCell, (u32, u64)>,
}

impl WorldPartition {
    /// Opens a world from its root directory.
    pub fn open(root: impl AsRef<Path>) -> SceneResult<Self> {
        let root = root.as_ref().to_path_buf();
        let manifest = load_manifest(&root)?;
        let catalog = manifest.cells.iter().copied().collect();
        Ok(Self {
            root,
            manifest,
            config: StreamingConfig::default(),
            catalog,
            loaded: HashMap::new(),
            memory: HashMap::new(),
            scratch_want: HashSet::new(),
            scratch_to_load: Vec::new(),
            scratch_to_unload: Vec::new(),
            last_viewer_cell: None,
            catalog_dirty: true,
            frame: 0,
            load_failures: HashMap::new(),
        })
    }

    /// Creates a world from in-memory cells (tests and generated worlds).
    pub fn in_memory(
        cell_size: f32,
        origin: [f32; 3],
        cells: HashMap<PartitionCell, Vec<ActorRecord>>,
    ) -> Self {
        let catalog: HashSet<PartitionCell> = cells.keys().copied().collect();
        let mut manifest = WorldManifest::new("memory", cell_size, 0);
        manifest.origin = origin;
        manifest.cells = catalog.iter().copied().collect();
        Self {
            root: PathBuf::new(),
            manifest,
            config: StreamingConfig::default(),
            catalog,
            loaded: HashMap::new(),
            memory: cells,
            scratch_want: HashSet::new(),
            scratch_to_load: Vec::new(),
            scratch_to_unload: Vec::new(),
            last_viewer_cell: None,
            catalog_dirty: true,
            frame: 0,
            load_failures: HashMap::new(),
        }
    }

    /// Edge length of a cell.
    pub fn cell_size(&self) -> f32 {
        self.manifest.cell_size
    }

    /// Cell containing a world position.
    pub fn cell_at(&self, world_pos: Vec3) -> PartitionCell {
        PartitionCell::from_world(
            self.manifest.cell_size,
            self.manifest.origin,
            world_pos.to_array(),
        )
    }

    /// Whether the cell is currently loaded.
    pub fn is_loaded(&self, cell: PartitionCell) -> bool {
        self.loaded.contains_key(&cell)
    }

    /// Iterates over the loaded cells.
    pub fn loaded_cells(&self) -> impl Iterator<Item = PartitionCell> + '_ {
        self.loaded.keys().copied()
    }

    /// Number of entities in all loaded cells.
    pub fn loaded_entity_count(&self) -> usize {
        self.loaded.values().map(|c| c.entities.len()).sum()
    }

    /// Editor: force-load a cell regardless of streaming budget.
    pub fn force_load(&mut self, world: &mut World, cell: PartitionCell) -> SceneResult<()> {
        if self.is_loaded(cell) {
            return Ok(());
        }
        if self.catalog.insert(cell) {
            self.catalog_dirty = true;
        }
        self.load_failures.remove(&cell);
        self.load_cell(world, cell).map(|_| ())
    }

    /// Editor: force-unload a cell.
    pub fn force_unload(&mut self, world: &mut World, cell: PartitionCell) {
        self.unload_cell(world, cell);
    }

    /// Disk/catalog cells known to this partition.
    pub fn catalog_cells(&self) -> impl Iterator<Item = PartitionCell> + '_ {
        self.catalog.iter().copied()
    }

    /// Load / unload cells around `viewer_pos`, respecting hysteresis and budget.
    ///
    /// Budgets (SCENE-01/04): at most `max_loads` cell loads (reloads included)
    /// and `max_actors_per_tick` spawned actors per tick; the first cell always
    /// loads whole. Failed loads are reported in [`StreamingReport::failed`]
    /// and retried with exponential backoff (SCENE-03).
    pub fn tick(&mut self, world: &mut World, viewer_pos: Vec3) -> StreamingReport {
        self.frame += 1;
        let mut report = StreamingReport::default();
        report.written = self.writeback_dirty(world);

        let viewer = self.cell_at(viewer_pos);
        let mut loads_left = self.config.budget.max_loads;
        let mut actors_used = 0usize;
        self.reload_changed(world, &mut report, &mut loads_left, &mut actors_used);

        // Wanted set cached: rebuilt only when the viewer cell or the catalog
        // changed (SCENE-02).
        if self.last_viewer_cell != Some(viewer) || self.catalog_dirty {
            self.scratch_want.clear();
            for dy in -self.config.load_radius..=self.config.load_radius {
                for dx in -self.config.load_radius..=self.config.load_radius {
                    let cell = PartitionCell {
                        x: viewer.x + dx,
                        y: viewer.y + dy,
                    };
                    if self.catalog.contains(&cell) {
                        self.scratch_want.insert(cell);
                    }
                }
            }
            self.last_viewer_cell = Some(viewer);
            self.catalog_dirty = false;
        }

        let unload_r = self.config.unload_radius.max(self.config.load_radius);
        let mut to_unload = std::mem::take(&mut self.scratch_to_unload);
        to_unload.clear();
        to_unload.extend(
            self.loaded
                .keys()
                .copied()
                .filter(|c| (c.x - viewer.x).abs().max((c.y - viewer.y).abs()) > unload_r),
        );
        to_unload.sort_by_key(|c| (c.y, c.x));
        to_unload.truncate(self.config.budget.max_unloads);
        for cell in to_unload.drain(..) {
            self.unload_cell(world, cell);
            report.unloaded.push(cell);
        }
        self.scratch_to_unload = to_unload;

        let mut to_load = std::mem::take(&mut self.scratch_to_load);
        to_load.clear();
        to_load.extend(
            self.scratch_want
                .iter()
                .copied()
                .filter(|c| !self.loaded.contains_key(c) && self.retry_due(*c)),
        );
        to_load.sort_by_key(|c| {
            let d = (c.x - viewer.x).abs() + (c.y - viewer.y).abs();
            (d, c.y, c.x)
        });
        for cell in to_load.drain(..) {
            if loads_left == 0 {
                break;
            }
            // Actor budget: defer a cell whose (known, memory) actor count
            // would overflow it; disk cells are accounted after loading.
            if actors_used > 0
                && let Some(known) = self.memory.get(&cell).map(|v| v.len())
                && actors_used + known > self.config.budget.max_actors_per_tick
            {
                continue;
            }
            match self.load_cell(world, cell) {
                Ok(actors) => {
                    loads_left -= 1;
                    actors_used += actors;
                    report.actors_loaded += actors;
                    self.load_failures.remove(&cell);
                    report.loaded.push(cell);
                }
                Err(e) => {
                    self.record_failure(cell);
                    report.failed.push((cell, e.to_string()));
                }
            }
        }
        self.scratch_to_load = to_load;
        report
    }

    /// Whether a failed cell is due for another load attempt this tick.
    fn retry_due(&self, cell: PartitionCell) -> bool {
        match self.load_failures.get(&cell) {
            Some((_, retry_at)) => *retry_at <= self.frame,
            None => true,
        }
    }

    fn record_failure(&mut self, cell: PartitionCell) {
        let entry = self.load_failures.entry(cell).or_insert((0, 0));
        entry.0 += 1;
        let backoff = 1u64 << entry.0.min(6);
        entry.1 = self.frame + backoff;
    }

    /// Loads one cell and spawns its actors. Returns the actor count spawned.
    fn load_cell(&mut self, world: &mut World, cell: PartitionCell) -> SceneResult<usize> {
        let actors = if let Some(mem) = self.memory.get(&cell) {
            mem.clone()
        } else {
            load_cell_actors(&self.root, cell)?
        };
        let mtime = cell_mtime(&self.root, cell);
        let record_index = build_record_index(&actors);
        let count = actors.len();
        let entities = spawn_actors(world, cell, &actors);
        self.loaded.insert(
            cell,
            LoadedCell {
                entities,
                records: actors,
                record_index,
                mtime,
            },
        );
        Ok(count)
    }

    fn unload_cell(&mut self, world: &mut World, cell: PartitionCell) {
        if let Some(loaded) = self.loaded.remove(&cell) {
            for e in loaded.entities {
                world.despawn(e);
            }
        }
    }

    /// Reloads cells whose files changed, within the same load/actor budgets
    /// as regular loads (SCENE-04): deferred cells stay stale and are picked
    /// up by a later tick. Parse failures keep the resident copy and report.
    fn reload_changed(
        &mut self,
        world: &mut World,
        report: &mut StreamingReport,
        loads_left: &mut usize,
        actors_used: &mut usize,
    ) {
        if self.root.as_os_str().is_empty() {
            return;
        }
        let mut cells = std::mem::take(&mut self.scratch_to_unload);
        cells.clear();
        cells.extend(self.loaded.keys().copied());
        for cell in cells.drain(..) {
            if *loads_left == 0 {
                break;
            }
            if !self.retry_due(cell) {
                continue;
            }
            let Some(disk) = cell_mtime(&self.root, cell) else {
                continue;
            };
            let stale = self
                .loaded
                .get(&cell)
                .and_then(|l| l.mtime)
                .is_none_or(|known| disk > known);
            if !stale {
                continue;
            }
            if *actors_used > 0 && *actors_used >= self.config.budget.max_actors_per_tick {
                break;
            }
            // Parse the replacement cell completely before touching the
            // resident one: a broken edit on disk must not despawn the
            // working copy and then fail to bring anything back.
            let actors = match load_cell_actors(&self.root, cell) {
                Ok(actors) => actors,
                Err(e) => {
                    self.record_failure(cell);
                    report.failed.push((cell, e.to_string()));
                    continue;
                }
            };
            let mtime = cell_mtime(&self.root, cell);
            let record_index = build_record_index(&actors);
            let count = actors.len();
            self.unload_cell(world, cell);
            let entities = spawn_actors(world, cell, &actors);
            self.loaded.insert(
                cell,
                LoadedCell {
                    entities,
                    records: actors,
                    record_index,
                    mtime,
                },
            );
            *loads_left -= 1;
            *actors_used += count;
            report.actors_loaded += count;
            self.load_failures.remove(&cell);
            report.reloaded.push(cell);
        }
        self.scratch_to_unload = cells;
    }

    fn writeback_dirty(&self, world: &World) -> usize {
        if self.root.as_os_str().is_empty() {
            return 0;
        }
        let q = Query::<(&StreamedActor, &Transform), Changed<Transform>>::new();
        let mut n = 0;
        for (actor, xf) in q.iter(world) {
            // Start from the record as loaded so fields the ECS does not carry
            // (tags) survive a move; only position/yaw come from the live ECS.
            let mut record = self
                .loaded
                .get(&actor.cell)
                .and_then(|loaded| {
                    loaded
                        .record_index
                        .get(&actor.id)
                        .and_then(|&i| loaded.records.get(i))
                        .cloned()
                })
                .unwrap_or_else(|| ActorRecord {
                    id: actor.id.clone(),
                    kind: actor.kind.clone(),
                    position: xf.translation.to_array(),
                    yaw: yaw_from_quat(xf.rotation),
                    tags: Vec::new(),
                });
            record.position = xf.translation.to_array();
            record.yaw = yaw_from_quat(xf.rotation);
            if save_actor(&self.root, actor.cell, &record).is_ok() {
                n += 1;
            }
        }
        n
    }
}

fn spawn_actors(world: &mut World, cell: PartitionCell, actors: &[ActorRecord]) -> Vec<Entity> {
    actors.iter().map(|a| spawn_actor(world, cell, a)).collect()
}

fn spawn_actor(world: &mut World, cell: PartitionCell, actor: &ActorRecord) -> Entity {
    world.spawn_bundle((
        StreamedActor {
            cell,
            id: actor.id.clone(),
            kind: actor.kind.clone(),
        },
        Transform {
            translation: Vec3::from_array(actor.position),
            rotation: Quat::from_rotation_y(actor.yaw),
            scale: Vec3::ONE,
        },
    ))
}

fn yaw_from_quat(q: Quat) -> f32 {
    let f = q * Vec3::Z;
    f.x.atan2(f.z)
}

/// Pulls [`WorldPartition`] out of the ECS world, ticks it, puts it back.
///
/// ```ignore
/// world.insert_resource(WorldPartition::open("worlds/arena")?);
/// // each frame:
/// redox_scene::tick_streaming(world, camera_pos);
/// ```
pub fn tick_streaming(world: &mut World, viewer_pos: Vec3) -> Option<StreamingReport> {
    let mut partition = world.remove_resource::<WorldPartition>()?;
    let report = partition.tick(world, viewer_pos);
    world.insert_resource(partition);
    Some(report)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::ofpa::{WorldManifest, load_cell_actors, write_world};

    fn temp_root(tag: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("redox_partition_test_{}_{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        root
    }

    #[test]
    fn moving_an_actor_preserves_its_tags_on_writeback() {
        let root = temp_root("tags");
        let cell = PartitionCell { x: 0, y: 0 };
        let actor = ActorRecord {
            id: "hero".to_string(),
            kind: "character".to_string(),
            position: [1.0, 0.0, 2.0],
            yaw: 0.0,
            tags: vec!["quest".to_string(), "npc".to_string()],
        };
        let manifest = WorldManifest::new("test", 10.0, 7);
        write_world(&root, manifest, &[(cell, vec![actor])]).unwrap();

        let mut partition = WorldPartition::open(&root).unwrap();
        let mut world = World::new();
        partition.force_load(&mut world, cell).unwrap();
        let entity = world
            .query::<(Entity, &StreamedActor)>()
            .iter(&world)
            .map(|(e, _)| e)
            .next()
            .expect("one streamed actor");
        // Mark the transform changed by moving the actor, then tick: writeback
        // runs at the start of the tick.
        let moved = Transform {
            translation: Vec3::new(5.0, 0.0, 6.0),
            ..Transform::IDENTITY
        };
        world.add_component(entity, moved);
        let report = partition.tick(&mut world, Vec3::ZERO);
        assert_eq!(report.written, 1);

        let saved = load_cell_actors(&root, cell).unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].tags, vec!["quest".to_string(), "npc".to_string()]);
        assert_eq!(saved[0].position, [5.0, 0.0, 6.0]);
        assert_eq!(saved[0].kind, "character");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn failed_load_is_reported_and_retried_after_backoff() {
        let root = temp_root("load_failure");
        let cell = PartitionCell { x: 0, y: 0 };
        let actor = ActorRecord {
            id: "hero".to_string(),
            kind: "character".to_string(),
            position: [0.0, 0.0, 0.0],
            yaw: 0.0,
            tags: Vec::new(),
        };
        write_world(&root, WorldManifest::new("test", 10.0, 7), &[(cell, vec![actor])])
            .unwrap();
        std::fs::write(root.join("cells/0_0/hero.ron"), "not ron {{{").unwrap();

        let mut partition = WorldPartition::open(&root).unwrap();
        let mut world = World::new();
        let first = partition.tick(&mut world, Vec3::ZERO);
        assert_eq!(first.loaded.len(), 0);
        assert_eq!(first.failed.len(), 1, "failure is reported: {first:?}");
        assert_eq!(first.failed[0].0, cell);

        let second = partition.tick(&mut world, Vec3::ZERO);
        assert!(
            second.failed.is_empty(),
            "backoff: no retry on the very next tick: {second:?}"
        );

        let third = partition.tick(&mut world, Vec3::ZERO);
        assert_eq!(third.failed.len(), 1, "retry after the backoff window");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn actor_budget_defers_the_second_cell() {
        let make_actors = |prefix: &str| {
            (0..400)
                .map(|i| ActorRecord {
                    id: format!("{prefix}{i}"),
                    kind: "k".to_string(),
                    position: [0.0, 0.0, 0.0],
                    yaw: 0.0,
                    tags: Vec::new(),
                })
                .collect::<Vec<_>>()
        };
        let mut cells = HashMap::new();
        cells.insert(PartitionCell { x: 0, y: 0 }, make_actors("a"));
        cells.insert(PartitionCell { x: 1, y: 0 }, make_actors("b"));
        let mut partition = WorldPartition::in_memory(10.0, [0.0; 3], cells);
        partition.config.budget.max_actors_per_tick = 512;
        partition.config.budget.max_loads = 8;

        let mut world = World::new();
        let first = partition.tick(&mut world, Vec3::new(5.0, 0.0, 5.0));
        assert_eq!(first.loaded.len(), 1, "second cell deferred by actor budget");
        assert_eq!(first.actors_loaded, 400);

        let second = partition.tick(&mut world, Vec3::new(5.0, 0.0, 5.0));
        assert_eq!(second.loaded, vec![PartitionCell { x: 1, y: 0 }]);
        assert_eq!(partition.loaded_entity_count(), 800);
    }
}
