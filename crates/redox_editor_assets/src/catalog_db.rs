//! SQLite editor-catalog pilot (F9-09, feature `catalog-sqlite`).
//!
//! A disposable index over the asset registry: `.meta` sidecars stay the source of truth,
//! and deleting the database file rebuilds cleanly from a rescan. The database lives at
//! `<project>/.redox/editor.db` next to the thumbnail cache, in WAL mode with
//! `PRAGMA user_version` migrations (v1: assets + refs + thumbs).

use std::path::Path;

use rusqlite::{Connection, params};

/// One catalogued asset.
#[derive(Clone, Debug, PartialEq)]
pub struct CatalogRow {
    /// Asset GUID as text.
    pub guid: String,
    /// Path relative to the assets root.
    pub path: String,
    /// Kind debug name (`Mesh`, `Texture`, ...).
    pub kind: String,
    /// Import status debug text.
    pub status: String,
    /// XXH64 content hash bits (stored as a signed integer bit pattern).
    pub source_hash: u64,
    /// Importer version from the sidecar (0 when the registry does not expose it).
    pub importer_version: i64,
    /// File size in bytes.
    pub size: i64,
    /// Modification time, nanoseconds since the Unix epoch.
    pub mtime_ns: i64,
}

/// The pilot catalog database.
pub struct CatalogDb {
    conn: Connection,
}

const SCHEMA_V1: &str = "
CREATE TABLE IF NOT EXISTS assets (
    guid TEXT PRIMARY KEY,
    path TEXT NOT NULL,
    kind TEXT NOT NULL,
    status TEXT NOT NULL,
    source_hash INTEGER NOT NULL,
    importer_version INTEGER NOT NULL,
    size INTEGER NOT NULL,
    mtime_ns INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_assets_path ON assets(path);
CREATE INDEX IF NOT EXISTS idx_assets_kind_status ON assets(kind, status);
CREATE TABLE IF NOT EXISTS refs (
    asset_guid TEXT NOT NULL,
    scene_path TEXT NOT NULL,
    entity TEXT NOT NULL,
    component TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_refs_asset ON refs(asset_guid);
CREATE TABLE IF NOT EXISTS thumbs (
    guid TEXT PRIMARY KEY,
    path TEXT NOT NULL,
    source_hash INTEGER NOT NULL
);
";

impl CatalogDb {
    /// Opens (creating and migrating as needed) the catalog at `path`.
    pub fn open(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        }
        let conn = Connection::open(path)
            .map_err(|e| format!("cannot open catalog {}: {e}", path.display()))?;
        conn.execute_batch("PRAGMA journal_mode=WAL;")
            .map_err(|e| format!("catalog WAL mode: {e}"))?;
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(|e| format!("catalog user_version: {e}"))?;
        if version == 0 {
            conn.execute_batch(SCHEMA_V1)
                .map_err(|e| format!("catalog schema v1: {e}"))?;
            conn.execute_batch("PRAGMA user_version=1;")
                .map_err(|e| format!("catalog user_version write: {e}"))?;
        } else if version != 1 {
            return Err(format!("catalog schema version {version} is not supported"));
        }
        Ok(Self { conn })
    }

    /// Inserts or replaces asset rows in one transaction.
    pub fn upsert_assets(&mut self, rows: &[CatalogRow]) -> Result<(), String> {
        let tx = self
            .conn
            .transaction()
            .map_err(|e| format!("catalog transaction: {e}"))?;
        {
            let mut stmt = tx
                .prepare(
                    "INSERT INTO assets (guid, path, kind, status, source_hash, importer_version, size, mtime_ns)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                     ON CONFLICT(guid) DO UPDATE SET
                       path = excluded.path, kind = excluded.kind, status = excluded.status,
                       source_hash = excluded.source_hash,
                       importer_version = excluded.importer_version,
                       size = excluded.size, mtime_ns = excluded.mtime_ns",
                )
                .map_err(|e| format!("catalog prepare upsert: {e}"))?;
            for row in rows {
                stmt.execute(params![
                    row.guid,
                    row.path,
                    row.kind,
                    row.status,
                    row.source_hash as i64,
                    row.importer_version,
                    row.size,
                    row.mtime_ns,
                ])
                .map_err(|e| format!("catalog upsert {}: {e}", row.path))?;
            }
        }
        tx.commit().map_err(|e| format!("catalog commit: {e}"))
    }

    /// Replaces all reference rows (bulk fill from a registry scan).
    pub fn upsert_refs(&mut self, rows: &[(String, String, String, String)]) -> Result<(), String> {
        let tx = self
            .conn
            .transaction()
            .map_err(|e| format!("catalog transaction: {e}"))?;
        tx.execute("DELETE FROM refs", [])
            .map_err(|e| format!("catalog refs clear: {e}"))?;
        {
            let mut stmt = tx
                .prepare(
                    "INSERT INTO refs (asset_guid, scene_path, entity, component) VALUES (?1, ?2, ?3, ?4)",
                )
                .map_err(|e| format!("catalog prepare refs: {e}"))?;
            for (guid, scene, entity, component) in rows {
                stmt.execute(params![guid, scene, entity, component])
                    .map_err(|e| format!("catalog ref upsert: {e}"))?;
            }
        }
        tx.commit().map_err(|e| format!("catalog commit: {e}"))
    }

    /// Assets matching all given filters (empty text matches everything).
    pub fn query_visible(
        &self,
        text: &str,
        kind: Option<&str>,
        status: Option<&str>,
    ) -> Result<Vec<CatalogRow>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT guid, path, kind, status, source_hash, importer_version, size, mtime_ns
                 FROM assets
                 WHERE (?1 = '' OR instr(lower(path), lower(?1)) > 0)
                   AND (?2 IS NULL OR kind = ?2)
                   AND (?3 IS NULL OR status = ?3)
                 ORDER BY path",
            )
            .map_err(|e| format!("catalog prepare query: {e}"))?;
        let rows = stmt
            .query_map(params![text, kind, status], |row| {
                Ok(CatalogRow {
                    guid: row.get(0)?,
                    path: row.get(1)?,
                    kind: row.get(2)?,
                    status: row.get(3)?,
                    source_hash: row.get::<_, i64>(4)? as u64,
                    importer_version: row.get(5)?,
                    size: row.get(6)?,
                    mtime_ns: row.get(7)?,
                })
            })
            .map_err(|e| format!("catalog query: {e}"))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| format!("catalog row: {e}"))?);
        }
        Ok(out)
    }

    /// Number of catalogued assets.
    pub fn count(&self) -> Result<usize, String> {
        self.conn
            .query_row("SELECT COUNT(*) FROM assets", [], |row| {
                row.get::<_, i64>(0)
            })
            .map(|n| n.max(0) as usize)
            .map_err(|e| format!("catalog count: {e}"))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn row(guid: &str, path: &str, kind: &str) -> CatalogRow {
        CatalogRow {
            guid: guid.to_owned(),
            path: path.to_owned(),
            kind: kind.to_owned(),
            status: "UpToDate".to_owned(),
            source_hash: 42,
            importer_version: 1,
            size: 10,
            mtime_ns: 1_000,
        }
    }

    fn temp_db(tag: &str) -> (PathBuf, CatalogDb) {
        let dir = std::env::temp_dir().join(format!("redox_catalog_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("editor.db");
        (path.clone(), CatalogDb::open(&path).unwrap())
    }

    use std::path::PathBuf;

    #[test]
    fn upsert_query_and_persistence_round_trip() {
        let (path, mut db) = temp_db("basic");
        db.upsert_assets(&[
            row("g1", "tex/rock.png", "Texture"),
            row("g2", "meshes/rock.glb", "Mesh"),
            row("g3", "tex/wood.png", "Texture"),
        ])
        .unwrap();
        assert_eq!(db.count().unwrap(), 3);

        let by_text = db.query_visible("ROCK", None, None).unwrap();
        assert_eq!(by_text.len(), 2);
        let by_kind = db.query_visible("", Some("Texture"), None).unwrap();
        assert_eq!(by_kind.len(), 2);
        let none = db.query_visible("", Some("Scene"), None).unwrap();
        assert!(none.is_empty());

        // Reopen: WAL persistence keeps the rows; upsert replaces by guid.
        drop(db);
        let mut db = CatalogDb::open(&path).unwrap();
        assert_eq!(db.count().unwrap(), 3);
        db.upsert_assets(&[CatalogRow {
            path: "tex/stone.png".to_owned(),
            ..row("g1", "tex/rock.png", "Texture")
        }])
        .unwrap();
        assert_eq!(db.count().unwrap(), 3);
        assert_eq!(db.query_visible("stone", None, None).unwrap().len(), 1);

        // Deleting the database rebuilds an empty catalog cleanly.
        drop(db);
        std::fs::remove_file(&path).unwrap();
        let _ = std::fs::remove_file(path.with_extension("db-wal"));
        let _ = std::fs::remove_file(path.with_extension("db-shm"));
        let db = CatalogDb::open(&path).unwrap();
        assert_eq!(db.count().unwrap(), 0);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    #[ignore = "release measurement: cargo test -p redox_editor_assets --features catalog-sqlite --release catalog_db:: -- --ignored --nocapture"]
    fn catalog_locates_12k_assets_fast() {
        let (_path, mut db) = temp_db("bench");
        let rows: Vec<CatalogRow> = (0..12_000)
            .map(|i| {
                row(
                    &format!("guid{i:05}"),
                    &format!("dir{}/file_{i:05}.png", i % 97),
                    if i % 3 == 0 { "Mesh" } else { "Texture" },
                )
            })
            .collect();
        let started = std::time::Instant::now();
        db.upsert_assets(&rows).unwrap();
        eprintln!(
            "populate 12000 rows: {:.1} ms",
            started.elapsed().as_secs_f64() * 1e3
        );

        let started = std::time::Instant::now();
        let reps = 50;
        let mut found = 0;
        for _ in 0..reps {
            found = db
                .query_visible("file_001", Some("Texture"), None)
                .unwrap()
                .len();
        }
        let per_query_ms = started.elapsed().as_secs_f64() * 1e3 / reps as f64;
        eprintln!("sql filtered query: {per_query_ms:.3} ms ({found} hits)");

        let started = std::time::Instant::now();
        let mut vec_hits = 0;
        for _ in 0..reps {
            vec_hits = rows
                .iter()
                .filter(|r| r.kind == "Texture" && r.path.to_lowercase().contains("file_001"))
                .count();
        }
        let vec_ms = started.elapsed().as_secs_f64() * 1e3 / reps as f64;
        eprintln!("vec scan equivalent: {vec_ms:.3} ms ({vec_hits} hits)");
        let _ = std::fs::remove_dir_all(_path.parent().unwrap());
    }
}
