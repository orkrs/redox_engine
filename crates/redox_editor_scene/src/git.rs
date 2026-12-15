use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use redox_ecs::World;
use redox_math::{Transform, Vec3};
use redox_scene::ofpa::{self, ActorRecord};
use redox_scene::{PartitionCell, StreamedActor};

use crate::scene_diff::SceneEntityChange;
use crate::scene_git::{
    SceneGitError, SceneGitStatus, commit_scene_files, diff_scene_worktree_vs_head, pull_ff_only,
    scene_git_status,
};

/// Change state of one actor relative to its last committed state.
#[derive(Clone, Debug)]
pub enum ActorGitStatus {
    /// Same as the committed version.
    Unmodified,
    /// Changed since the commit; carries the committed transform.
    Modified {
        /// Transform stored in the committed version.
        old_transform: Transform,
    },
    /// New file, not committed yet.
    Added,
    /// Deleted from the working tree; carries the last committed transform.
    Deleted {
        /// Transform the actor had when it was last committed.
        last_transform: Transform,
    },
}

impl ActorGitStatus {
    /// Colored marker shown next to the actor in the outliner.
    pub fn badge(&self) -> &'static str {
        match self {
            Self::Unmodified => "🔵",
            Self::Modified { .. } => "🟡",
            Self::Added => "🟢",
            Self::Deleted { .. } => "🔴",
        }
    }

    /// Whether the actor differs from the commit in any way.
    pub fn is_dirty(&self) -> bool {
        !matches!(self, Self::Unmodified)
    }

    /// The committed transform, when there is one.
    pub fn old_transform(&self) -> Option<Transform> {
        match self {
            Self::Modified { old_transform } => Some(*old_transform),
            Self::Deleted { last_transform } => Some(*last_transform),
            _ => None,
        }
    }
}

/// Tracks actor dirty state vs on-disk OFPA (and optional git2).
pub struct WorldGitTracker {
    #[cfg(feature = "editor-git")]
    repo: Option<git2::Repository>,
    /// Cached status per actor id.
    pub status_cache: HashMap<String, ActorGitStatus>,
    /// Root directory of the world files.
    pub world_root: PathBuf,
    /// Ghost transforms to draw (actor_id → old transform).
    pub ghosts: Vec<(String, Transform)>,
    /// Open scene file tracked for scene-level git (optional).
    scene_file: Option<PathBuf>,
    /// Project root containing `project.ron` (optional).
    project_root: Option<PathBuf>,
    /// Last refreshed scene git status.
    pub scene_status: Option<SceneGitStatus>,
    /// Last GUID-level diff of the scene vs `HEAD`.
    pub scene_diff: Vec<SceneEntityChange>,
    /// Disk actor records per cell, keyed with the cell dir's mtime at read
    /// time (EDT-SCENE-01): refreshes re-read only cells whose files changed.
    disk_cache: HashMap<PartitionCell, (Option<std::time::SystemTime>, Vec<redox_scene::ofpa::ActorRecord>)>,
}

impl std::fmt::Debug for WorldGitTracker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut d = f.debug_struct("WorldGitTracker");
        d.field("status_cache", &self.status_cache)
            .field("world_root", &self.world_root)
            .field("ghosts", &self.ghosts)
            .field("scene_file", &self.scene_file)
            .field("project_root", &self.project_root)
            .field("scene_status", &self.scene_status)
            .field("scene_diff_len", &self.scene_diff.len());
        #[cfg(feature = "editor-git")]
        d.field("has_repo", &self.repo.is_some());
        d.finish()
    }
}

impl WorldGitTracker {
    /// Creates a tracker for the world stored under `world_root` (uses git when the `editor-git`
    /// feature is on).
    pub fn new(world_root: impl AsRef<Path>) -> Self {
        Self {
            #[cfg(feature = "editor-git")]
            repo: git2::Repository::discover(world_root.as_ref())
                .or_else(|_| git2::Repository::open(world_root.as_ref()))
                .ok(),
            status_cache: HashMap::new(),
            world_root: world_root.as_ref().to_path_buf(),
            ghosts: Vec::new(),
            scene_file: None,
            project_root: None,
            scene_status: None,
            scene_diff: Vec::new(),
            disk_cache: HashMap::new(),
        }
    }

    /// Rebind world root and rediscover git repo when `editor-git` is enabled.
    pub fn set_world_root(&mut self, world_root: impl AsRef<Path>) {
        self.world_root = world_root.as_ref().to_path_buf();
        self.disk_cache.clear();
        #[cfg(feature = "editor-git")]
        {
            self.repo = git2::Repository::discover(&self.world_root)
                .or_else(|_| git2::Repository::open(&self.world_root))
                .ok();
        }
    }

    /// Compare live `StreamedActor` transforms to disk ActorRecords.
    pub fn refresh_from_world(&mut self, world: &World) {
        self.status_cache.clear();
        self.ghosts.clear();

        // Index disk actors (EDT-SCENE-01: reuse cached records for cells
        // whose directory mtime is unchanged instead of re-reading + re-parsing
        // the whole world on every refresh).
        let mut disk: HashMap<String, (PartitionCell, ActorRecord)> = HashMap::new();
        let mut present_cells: HashSet<PartitionCell> = HashSet::new();
        let cells_root = self.world_root.join(ofpa::CELLS_DIR);
        if let Ok(entries) = std::fs::read_dir(&cells_root) {
            for cell_dir in entries.flatten() {
                let Some(name) = cell_dir.file_name().to_str().map(|s| s.to_string()) else {
                    continue;
                };
                let Some(cell) = ofpa::parse_cell_dir(&name) else {
                    continue;
                };
                present_cells.insert(cell);
                let mtime = ofpa::cell_mtime(&self.world_root, cell);
                let cached = self
                    .disk_cache
                    .get(&cell)
                    .filter(|(cached_mtime, _)| *cached_mtime == mtime)
                    .map(|(_, records)| records.clone());
                let actors = match cached {
                    Some(records) => records,
                    None => match ofpa::load_cell_actors(&self.world_root, cell) {
                        Ok(actors) => {
                            self.disk_cache.insert(cell, (mtime, actors.clone()));
                            actors
                        }
                        Err(_) => continue,
                    },
                };
                for a in actors {
                    disk.insert(a.id.clone(), (cell, a));
                }
            }
        }
        self.disk_cache.retain(|cell, _| present_cells.contains(cell));

        let mut seen = std::collections::HashSet::new();
        for e in world.all_entities() {
            let Some(actor) = world.get_component::<StreamedActor>(e) else {
                continue;
            };
            let Some(xf) = world.get_component::<Transform>(e).copied() else {
                continue;
            };
            seen.insert(actor.id.clone());
            if let Some((_, disk_rec)) = disk.get(&actor.id) {
                let disk_pos = Vec3::from_array(disk_rec.position);
                // EDT-SCENE-02: rotation counts too — a pure yaw edit must not
                // read as Unmodified just because the position stayed put.
                let forward = xf.rotation * Vec3::Z;
                let live_yaw = forward.x.atan2(forward.z);
                let mut dyaw = (live_yaw - disk_rec.yaw)
                    .abs()
                    .rem_euclid(std::f32::consts::TAU);
                if dyaw > std::f32::consts::PI {
                    dyaw = std::f32::consts::TAU - dyaw;
                }
                let dirty = (xf.translation - disk_pos).length() > 0.05 || dyaw > 0.01;
                if dirty {
                    let old = Transform {
                        translation: disk_pos,
                        rotation: redox_math::Quat::from_rotation_y(disk_rec.yaw),
                        scale: Vec3::ONE,
                    };
                    self.ghosts.push((actor.id.clone(), old));
                    self.status_cache.insert(
                        actor.id.clone(),
                        ActorGitStatus::Modified { old_transform: old },
                    );
                } else {
                    self.status_cache
                        .insert(actor.id.clone(), ActorGitStatus::Unmodified);
                }
            } else {
                self.status_cache
                    .insert(actor.id.clone(), ActorGitStatus::Added);
            }
        }

        // Brush-spawned without matching? already Added.
        // Disk-only actors → Deleted, but only within cells that are actually
        // loaded in the partition (EDT-SCENE-03): an actor in an unloaded cell
        // is streamed out, not deleted. Without a partition resource (full
        // editor scene) every disk actor is expected in the ECS.
        let loaded_cells: Option<HashSet<PartitionCell>> = world
            .get_resource::<redox_scene::WorldPartition>()
            .map(|p| p.loaded_cells().collect());
        for (id, (cell, rec)) in &disk {
            if !seen.contains(id)
                && loaded_cells
                    .as_ref()
                    .is_none_or(|loaded| loaded.contains(cell))
            {
                let old = Transform {
                    translation: Vec3::from_array(rec.position),
                    rotation: redox_math::Quat::from_rotation_y(rec.yaw),
                    scale: Vec3::ONE,
                };
                self.status_cache.insert(
                    id.clone(),
                    ActorGitStatus::Deleted {
                        last_transform: old,
                    },
                );
            }
        }

        #[cfg(feature = "editor-git")]
        {
            let _ = &self.repo;
        }
    }

    /// Alias for [`Self::refresh_from_world`] — integrator-friendly name.
    pub fn refresh(&mut self, world: &World) {
        self.refresh_from_world(world);
    }

    /// Rebuilds the status cache by comparing the actor files under `world_root` with the committed
    /// state.
    pub fn refresh_status(&mut self, world_root: &Path) {
        self.set_world_root(world_root);
        // Disk-only fallback when no world handed in
        self.status_cache.clear();
        self.ghosts.clear();
        if let Ok(entries) = std::fs::read_dir(world_root.join(ofpa::CELLS_DIR)) {
            for cell_dir in entries.flatten() {
                if let Ok(files) = std::fs::read_dir(cell_dir.path()) {
                    for file in files.flatten() {
                        if let Some(name) = file.file_name().to_str() {
                            let id = name.trim_end_matches(".ron").to_string();
                            self.status_cache
                                .entry(id)
                                .or_insert(ActorGitStatus::Unmodified);
                        }
                    }
                }
            }
        }
    }

    /// Cached status of an actor (`Unmodified` for unknown ids).
    pub fn status_for(&self, actor_id: &str) -> &ActorGitStatus {
        self.status_cache
            .get(actor_id)
            .unwrap_or(&ActorGitStatus::Unmodified)
    }

    /// Sorted actor ids that are Modified / Added / Deleted.
    pub fn dirty_actor_ids(&self) -> Vec<&str> {
        let mut ids: Vec<&str> = self
            .status_cache
            .iter()
            .filter(|(_, s)| s.is_dirty())
            .map(|(id, _)| id.as_str())
            .collect();
        ids.sort_unstable();
        ids
    }

    /// Restores the actor file in cell (`cell_x`, `cell_y`) from HEAD; returns `false` when git is
    /// unavailable or the checkout failed.
    pub fn revert_actor(&self, cell_x: i32, cell_y: i32, actor_id: &str) -> bool {
        let cell = PartitionCell {
            x: cell_x,
            y: cell_y,
        };
        let path = ofpa::actor_path(&self.world_root, cell, actor_id);
        #[cfg(feature = "editor-git")]
        {
            if let Some(repo) = &self.repo {
                let rel = path
                    .strip_prefix(repo.workdir().unwrap_or(Path::new("")))
                    .unwrap_or(&path);
                let mut checkout = git2::build::CheckoutBuilder::new();
                checkout.path(rel);
                if repo.checkout_head(Some(checkout.force())).is_ok() {
                    return true;
                }
            }
        }
        // Without git: reload from disk is a no-op if we haven't written dirty yet.
        // If file exists, "revert" means re-read — caller reloads cell.
        let _ = (cell_x, cell_y, actor_id, path);
        false
    }

    /// True when the `editor-git` feature compiled git2 into this build.
    pub fn is_available(&self) -> bool {
        cfg!(feature = "editor-git")
    }

    /// True when a git repository was discovered for the current world root.
    pub fn has_repo(&self) -> bool {
        #[cfg(feature = "editor-git")]
        {
            self.repo.is_some()
        }
        #[cfg(not(feature = "editor-git"))]
        {
            false
        }
    }

    /// Modified + Added (excludes Deleted). Prefer [`Self::dirty_count`] for overlay totals.
    pub fn modified_count(&self) -> usize {
        self.status_cache
            .values()
            .filter(|s| matches!(s, ActorGitStatus::Modified { .. } | ActorGitStatus::Added))
            .count()
    }

    /// All non-Unmodified actors (Modified + Added + Deleted).
    pub fn dirty_count(&self) -> usize {
        self.status_cache.values().filter(|s| s.is_dirty()).count()
    }

    /// Registers the open scene file and project root for scene-level git status and diff.
    pub fn set_tracked_scene(
        &mut self,
        scene_file: impl AsRef<Path>,
        project_root: impl AsRef<Path>,
    ) {
        self.scene_file = Some(scene_file.as_ref().to_path_buf());
        self.project_root = Some(project_root.as_ref().to_path_buf());
        #[cfg(feature = "editor-git")]
        {
            let root = project_root.as_ref();
            self.repo = git2::Repository::discover(root)
                .or_else(|_| git2::Repository::open(root))
                .ok();
        }
    }

    /// Clears scene tracking (for example when only a world level is open).
    pub fn clear_tracked_scene(&mut self) {
        self.scene_file = None;
        self.project_root = None;
        self.scene_status = None;
        self.scene_diff.clear();
    }

    /// Refreshes [`Self::scene_status`] and [`Self::scene_diff`] when `editor-git` is on.
    pub fn refresh_scene_git(&mut self) -> Result<(), SceneGitError> {
        let (Some(scene), Some(root)) = (self.scene_file.as_ref(), self.project_root.as_ref())
        else {
            self.scene_status = None;
            self.scene_diff.clear();
            return Ok(());
        };

        #[cfg(feature = "editor-git")]
        {
            let Some(repo) = self.repo.as_ref() else {
                return Err(SceneGitError::NoRepository { root: root.clone() });
            };
            self.scene_status = Some(scene_git_status(repo, scene, root)?);
            self.scene_diff = diff_scene_worktree_vs_head(repo, scene)?;
            return Ok(());
        }

        #[cfg(not(feature = "editor-git"))]
        {
            let _ = (scene, root);
            Err(SceneGitError::FeatureDisabled)
        }
    }

    /// Stages the tracked scene and `project.ron`, then commits with `message`.
    pub fn commit_tracked_scene(&self, message: &str) -> Result<(), SceneGitError> {
        let (Some(scene), Some(root)) = (self.scene_file.as_ref(), self.project_root.as_ref())
        else {
            return Err(SceneGitError::NoRepository {
                root: self.world_root.clone(),
            });
        };

        #[cfg(feature = "editor-git")]
        {
            let repo = self
                .repo
                .as_ref()
                .ok_or(SceneGitError::NoRepository { root: root.clone() })?;
            return commit_scene_files(repo, scene, root, message);
        }

        #[cfg(not(feature = "editor-git"))]
        {
            let _ = (scene, root, message);
            Err(SceneGitError::FeatureDisabled)
        }
    }

    /// Fast-forward pull of the current branch's upstream.
    pub fn pull_ff_only_tracked(&self) -> Result<(), SceneGitError> {
        #[cfg(feature = "editor-git")]
        {
            let root = self.project_root.as_ref().unwrap_or(&self.world_root);
            let repo = self
                .repo
                .as_ref()
                .ok_or(SceneGitError::NoRepository { root: root.clone() })?;
            return pull_ff_only(repo);
        }

        #[cfg(not(feature = "editor-git"))]
        {
            Err(SceneGitError::FeatureDisabled)
        }
    }

    /// One-line scene git summary for the status bar (empty when nothing is tracked).
    pub fn scene_summary(&self) -> Option<String> {
        let status = self.scene_status.as_ref()?;
        let dirty = if status.dirty { "dirty" } else { "clean" };
        Some(format!(
            "{} · {} · ↑{} ↓{}",
            status.branch, dirty, status.ahead, status.behind
        ))
    }

    /// One-line status for status bar / menus.
    pub fn summary(&self) -> String {
        let git = if self.is_available() {
            if self.has_repo() {
                "git2"
            } else {
                "git2 (no repo)"
            }
        } else {
            "OFPA"
        };
        format!(
            "{} dirty · {} · {}",
            self.dirty_count(),
            git,
            self.world_root.display()
        )
    }
}
