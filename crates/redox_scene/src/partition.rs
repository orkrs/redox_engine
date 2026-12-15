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
}

impl Default for StreamingBudget {
    fn default() -> Self {
        Self {
            max_loads: 2,
            max_unloads: 4,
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
    /// Number of files written back.
    pub written: usize,
}

struct LoadedCell {
    entities: Vec<Entity>,
    /// Original actor records as loaded, so writeback can preserve fields the
    /// ECS does not carry (tags) instead of recreating the record from scratch.
    records: Vec<ActorRecord>,
    mtime: Option<SystemTime>,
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
        self.catalog.insert(cell);
        self.load_cell(world, cell)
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
    pub fn tick(&mut self, world: &mut World, viewer_pos: Vec3) -> StreamingReport {
        let mut report = StreamingReport::default();
        report.written = self.writeback_dirty(world);

        let viewer = self.cell_at(viewer_pos);
        self.reload_changed(world, &mut report);

        let mut want = HashSet::new();
        for dy in -self.config.load_radius..=self.config.load_radius {
            for dx in -self.config.load_radius..=self.config.load_radius {
                let cell = PartitionCell {
                    x: viewer.x + dx,
                    y: viewer.y + dy,
                };
                if self.catalog.contains(&cell) {
                    want.insert(cell);
                }
            }
        }

        let unload_r = self.config.unload_radius.max(self.config.load_radius);
        let mut to_unload: Vec<_> = self
            .loaded
            .keys()
            .copied()
            .filter(|c| (c.x - viewer.x).abs().max((c.y - viewer.y).abs()) > unload_r)
            .collect();
        to_unload.sort_by_key(|c| (c.y, c.x));
        to_unload.truncate(self.config.budget.max_unloads);

        let mut to_load: Vec<_> = want
            .into_iter()
            .filter(|c| !self.loaded.contains_key(c))
            .collect();
        to_load.sort_by_key(|c| {
            let d = (c.x - viewer.x).abs() + (c.y - viewer.y).abs();
            (d, c.y, c.x)
        });
        to_load.truncate(self.config.budget.max_loads);

        for cell in to_unload {
            self.unload_cell(world, cell);
            report.unloaded.push(cell);
        }
        for cell in to_load {
            if self.load_cell(world, cell).is_ok() {
                report.loaded.push(cell);
            }
        }
        report
    }

    fn load_cell(&mut self, world: &mut World, cell: PartitionCell) -> SceneResult<()> {
        let actors = if let Some(mem) = self.memory.get(&cell) {
            mem.clone()
        } else {
            load_cell_actors(&self.root, cell)?
        };
        let mtime = cell_mtime(&self.root, cell);
        let entities = spawn_actors(world, cell, &actors);
        self.loaded.insert(
            cell,
            LoadedCell {
                entities,
                records: actors,
                mtime,
            },
        );
        Ok(())
    }

    fn unload_cell(&mut self, world: &mut World, cell: PartitionCell) {
        if let Some(loaded) = self.loaded.remove(&cell) {
            for e in loaded.entities {
                world.despawn(e);
            }
        }
    }

    fn reload_changed(&mut self, world: &mut World, report: &mut StreamingReport) {
        if self.root.as_os_str().is_empty() {
            return;
        }
        let cells: Vec<_> = self.loaded.keys().copied().collect();
        for cell in cells {
            let Some(disk) = cell_mtime(&self.root, cell) else {
                continue;
            };
            let stale = self
                .loaded
                .get(&cell)
                .and_then(|l| l.mtime)
                .is_none_or(|known| disk > known);
            if stale {
                // Parse the replacement cell completely before touching the
                // resident one: a broken edit on disk must not despawn the
                // working copy and then fail to bring anything back.
                let Ok(actors) = load_cell_actors(&self.root, cell) else {
                    continue;
                };
                let mtime = cell_mtime(&self.root, cell);
                self.unload_cell(world, cell);
                let entities = spawn_actors(world, cell, &actors);
                self.loaded.insert(
                    cell,
                    LoadedCell {
                        entities,
                        records: actors,
                        mtime,
                    },
                );
                report.reloaded.push(cell);
            }
        }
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
                .and_then(|loaded| loaded.records.iter().find(|r| r.id == actor.id).cloned())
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
}
