//! One File Per Actor layout: `world.ron` + `cells/<cx>_<cz>/<id>.ron`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::{PartitionCell, SceneResult};

/// Directory under the world root that holds the cells.
pub const CELLS_DIR: &str = "cells";
/// Name of the manifest file.
pub const WORLD_FILE: &str = "world.ron";

fn default_schema_version() -> u32 {
    1
}

/// On-disk world header (`world.ron`).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorldManifest {
    /// Schema version of the file (defaults to 1 when absent).
    #[serde(default = "default_schema_version")]
    pub version: u32,
    /// Display name of the world.
    pub name: String,
    /// Edge length of a cell in world units.
    pub cell_size: f32,
    /// World position of the grid origin.
    pub origin: [f32; 3],
    /// Seed used to generate the world.
    pub seed: u64,
    /// Cells that exist on disk.
    pub cells: Vec<PartitionCell>,
}

impl WorldManifest {
    /// Creates an empty manifest of schema version 1.
    pub fn new(name: impl Into<String>, cell_size: f32, seed: u64) -> Self {
        Self {
            version: 1,
            name: name.into(),
            cell_size,
            origin: [0.0; 3],
            seed,
            cells: Vec::new(),
        }
    }
}

/// One actor saved as a `.ron` file inside a cell directory.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActorRecord {
    /// Unique id; also the file name (`<id>.ron`).
    pub id: String,
    /// Kind of actor, interpreted by the game.
    pub kind: String,
    /// World position.
    pub position: [f32; 3],
    /// Rotation around the Y axis in radians.
    #[serde(default)]
    pub yaw: f32,
    /// Free-form labels.
    #[serde(default)]
    pub tags: Vec<String>,
}

/// Path of the manifest file under `root`.
pub fn world_ron(root: impl AsRef<Path>) -> PathBuf {
    root.as_ref().join(WORLD_FILE)
}

/// Directory of a cell: `<root>/cells/<x>_<y>`.
pub fn cell_dir(root: impl AsRef<Path>, cell: PartitionCell) -> PathBuf {
    root.as_ref()
        .join(CELLS_DIR)
        .join(format!("{}_{}", cell.x, cell.y))
}

/// Path of one actor file inside a cell.
pub fn actor_path(root: impl AsRef<Path>, cell: PartitionCell, actor_id: &str) -> PathBuf {
    cell_dir(root, cell).join(format!("{actor_id}.ron"))
}

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Atomically writes content to `path` using a temporary file and atomic swap with backup.
/// The temp name carries a process-wide sequence number, so concurrent saves of
/// the same path from one process never share a temp file; a failed backup copy
/// aborts the write instead of being silently dropped.
pub fn write_atomic(path: impl AsRef<Path>, content: &[u8]) -> std::io::Result<()> {
    let path = path.as_ref();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = path.with_extension(format!("tmp.{}-{seq}", std::process::id()));
    fs::write(&tmp_path, content)?;

    if path.exists() {
        let bak_path = path.with_extension("bak");
        if let Err(e) = fs::copy(path, &bak_path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(e);
        }
    }

    match fs::rename(&tmp_path, path) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = fs::remove_file(&tmp_path);
            Err(e)
        }
    }
}

/// Parses `cx_cz` (and the older `cell_cx_cz`) directory names.
pub fn parse_cell_dir(name: &str) -> Option<PartitionCell> {
    let rest = name.strip_prefix("cell_").unwrap_or(name);
    let (xs, ys) = rest.split_once('_')?;
    Some(PartitionCell {
        x: xs.parse().ok()?,
        y: ys.parse().ok()?,
    })
}

/// Reads `world.ron`.
pub fn load_manifest(root: impl AsRef<Path>) -> SceneResult<WorldManifest> {
    let path = world_ron(&root);
    let text = fs::read_to_string(&path)?;
    Ok(ron::from_str(&text)?)
}

/// Writes `world.ron` atomically.
pub fn save_manifest(root: impl AsRef<Path>, manifest: &WorldManifest) -> SceneResult<()> {
    let root = root.as_ref();
    let pretty = ron::ser::PrettyConfig::new();
    let serialized = ron::ser::to_string_pretty(manifest, pretty)?;
    write_atomic(world_ron(root), serialized.as_bytes())?;
    Ok(())
}

/// Reads every actor file of a cell (an absent cell directory yields no actors).
pub fn load_cell_actors(
    root: impl AsRef<Path>,
    cell: PartitionCell,
) -> SceneResult<Vec<ActorRecord>> {
    let dir = cell_dir(root, cell);
    let mut actors = Vec::new();
    if !dir.is_dir() {
        return Ok(actors);
    }
    for entry in fs::read_dir(&dir)? {
        let path = entry?.path();
        if path.extension().is_some_and(|e| e == "ron") {
            let text = fs::read_to_string(&path)?;
            actors.push(ron::from_str(&text)?);
        }
    }
    Ok(actors)
}

/// Replaces a cell's directory with one file per actor.
///
/// The new cell is written to a staging directory next to the target and only
/// swapped in once every actor file serialized successfully; a failed write
/// leaves the previous cell directory untouched.
pub fn save_cell_actors(
    root: impl AsRef<Path>,
    cell: PartitionCell,
    actors: &[ActorRecord],
) -> SceneResult<()> {
    let dir = cell_dir(&root, cell);
    let parent = dir.parent().expect("cell dir has a parent").to_path_buf();
    fs::create_dir_all(&parent)?;
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let staging = parent.join(format!(".staging-{seq}"));
    let backup = parent.join(format!(".backup-{seq}"));

    let write_outcome = (|| -> SceneResult<()> {
        fs::create_dir_all(&staging)?;
        let pretty = ron::ser::PrettyConfig::new();
        for actor in actors {
            let serialized = ron::ser::to_string_pretty(actor, pretty.clone())?;
            write_atomic(
                staging.join(format!("{}.ron", actor.id)),
                serialized.as_bytes(),
            )?;
        }
        Ok(())
    })();
    if let Err(e) = write_outcome {
        let _ = fs::remove_dir_all(&staging);
        return Err(e);
    }

    let had_old = dir.exists();
    if had_old {
        fs::rename(&dir, &backup)?;
    }
    match fs::rename(&staging, &dir) {
        Ok(()) => {
            if had_old {
                let _ = fs::remove_dir_all(&backup);
            }
            Ok(())
        }
        Err(e) => {
            if had_old {
                let _ = fs::rename(&backup, &dir);
            }
            let _ = fs::remove_dir_all(&staging);
            Err(e.into())
        }
    }
}

/// Writes a single actor file atomically.
pub fn save_actor(
    root: impl AsRef<Path>,
    cell: PartitionCell,
    actor: &ActorRecord,
) -> SceneResult<()> {
    let pretty = ron::ser::PrettyConfig::new();
    let serialized = ron::ser::to_string_pretty(actor, pretty)?;
    write_atomic(actor_path(root, cell, &actor.id), serialized.as_bytes())?;
    Ok(())
}

/// Modification time of a cell directory, used to detect external edits.
pub fn cell_mtime(root: impl AsRef<Path>, cell: PartitionCell) -> Option<SystemTime> {
    fs::metadata(cell_dir(root, cell))
        .and_then(|m| m.modified())
        .ok()
}

/// Writes a full OFPA world (manifest + every cell).
pub fn write_world(
    root: impl AsRef<Path>,
    mut manifest: WorldManifest,
    cells: &[(PartitionCell, Vec<ActorRecord>)],
) -> SceneResult<()> {
    let root = root.as_ref();
    fs::create_dir_all(root)?;
    manifest.cells = cells.iter().map(|(c, _)| *c).collect();
    save_manifest(root, &manifest)?;
    for (cell, actors) in cells {
        save_cell_actors(root, *cell, actors)?;
    }
    // Drop cell directories that are no longer part of the world only after
    // every listed cell was written, so a failed write keeps the old tree.
    let cells_root = root.join(CELLS_DIR);
    if cells_root.is_dir() {
        for entry in fs::read_dir(&cells_root)? {
            let path = entry?.path();
            if path.is_dir()
                && let Some(parsed) = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .and_then(parse_cell_dir)
                && !cells.iter().any(|(c, _)| *c == parsed)
            {
                fs::remove_dir_all(&path)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_write_atomic_and_backup() {
        let temp_dir =
            std::env::temp_dir().join(format!("redox_atomic_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&temp_dir);
        let test_file = temp_dir.join("test.txt");

        // First write
        write_atomic(&test_file, b"version 1").unwrap();
        assert_eq!(fs::read_to_string(&test_file).unwrap(), "version 1");
        assert!(!test_file.with_extension("bak").exists());

        // Second write creates backup
        write_atomic(&test_file, b"version 2").unwrap();
        assert_eq!(fs::read_to_string(&test_file).unwrap(), "version 2");
        assert_eq!(
            fs::read_to_string(test_file.with_extension("bak")).unwrap(),
            "version 1"
        );

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_world_manifest_version() {
        let manifest = WorldManifest::new("TestWorld", 16.0, 42);
        assert_eq!(manifest.version, 1);
        let serialized = ron::to_string(&manifest).unwrap();
        let deserialized: WorldManifest = ron::from_str(&serialized).unwrap();
        assert_eq!(deserialized.version, 1);
    }
}
