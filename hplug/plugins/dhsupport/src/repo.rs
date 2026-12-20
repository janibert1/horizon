//! The LOD database: DHSupport's own SQLite file and schema, so the existing `data.sqlite` can be used as it is.
use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;

/// `LodModel.VERSION`: rows of another version are deleted by the third migration.
pub const LOD_VERSION: i64 = 2;

#[derive(Clone, Debug, PartialEq)]
pub struct StoredLod {
    pub data: Vec<u8>,
    pub beacons: Vec<u8>,
    /// seconds since the epoch
    pub timestamp: i64,
}

/// Opens (creating) the database and runs the three migrations of the Java plugin, each once.
pub fn open(path: &Path) -> rusqlite::Result<Connection> {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let c = Connection::open(path)?;
    c.busy_timeout(std::time::Duration::from_secs(10))?;
    c.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;")?;
    c.execute(
        "CREATE TABLE IF NOT EXISTS migrations (name STRING PRIMARY KEY, timestamp INTEGER)",
        [],
    )?;
    let migrations: [(&str, &str); 3] = [
        (
            "CreateLodsTable",
            "CREATE TABLE IF NOT EXISTS lods (worldId STRING NOT NULL, x INTEGER NOT NULL, z INTEGER NOT NULL, data BLOB NOT NULL, beacons BLOB NOT NULL, timestamp INTEGER NOT NULL, PRIMARY KEY (worldId, x, z))",
        ),
        (
            "AddLodVersionColumn",
            "ALTER TABLE lods ADD COLUMN version INT NULL",
        ),
        (
            "DeleteLodsWithoutVersion",
            "DELETE FROM lods WHERE version IS NULL",
        ),
    ];
    for (name, sql) in migrations {
        let done: Option<i64> = c
            .query_row(
                "SELECT timestamp FROM migrations WHERE name = ?",
                [name],
                |r| r.get(0),
            )
            .optional()?;
        if done.is_none() {
            c.execute(sql, [])?;
            c.execute(
                "INSERT INTO migrations (name, timestamp) VALUES (?, ?)",
                params![name, now_s()],
            )?;
        }
    }
    Ok(c)
}

pub fn now_s() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn save(
    c: &Connection,
    world: &str,
    x: i32,
    z: i32,
    data: &[u8],
    beacons: &[u8],
) -> rusqlite::Result<StoredLod> {
    let ts = now_s();
    c.execute(
        "REPLACE INTO lods (worldId, x, z, data, beacons, timestamp, version) VALUES (?, ?, ?, ?, ?, ?, ?)",
        params![world, x, z, data, beacons, ts, LOD_VERSION],
    )?;
    Ok(StoredLod {
        data: data.to_vec(),
        beacons: beacons.to_vec(),
        timestamp: ts,
    })
}

pub fn load(c: &Connection, world: &str, x: i32, z: i32) -> rusqlite::Result<Option<StoredLod>> {
    c.query_row(
        "SELECT data, beacons, timestamp FROM lods WHERE worldId = ? AND x = ? AND z = ? LIMIT 1",
        params![world, x, z],
        |r| {
            Ok(StoredLod {
                data: r.get(0)?,
                beacons: r.get(1)?,
                timestamp: r.get(2)?,
            })
        },
    )
    .optional()
}

pub fn exists(c: &Connection, world: &str, x: i32, z: i32) -> rusqlite::Result<bool> {
    c.query_row(
        "SELECT EXISTS( SELECT 1 FROM lods WHERE worldId = ? AND x = ? AND z = ? )",
        params![world, x, z],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n == 1)
}

pub fn delete(c: &Connection, world: &str, x: i32, z: i32) -> rusqlite::Result<bool> {
    c.execute(
        "DELETE FROM lods WHERE worldId = ? AND x = ? AND z = ?",
        params![world, x, z],
    )
    .map(|n| n > 0)
}

/// `trimLods`: delete what lies outside the box (section coordinates).
pub fn trim(
    c: &Connection,
    world: &str,
    lo_x: i32,
    lo_z: i32,
    hi_x: i32,
    hi_z: i32,
) -> rusqlite::Result<usize> {
    let n = c.execute(
        "DELETE FROM lods WHERE worldId = ? AND (x < ? OR z < ? OR x > ? OR z > ?)",
        params![world, lo_x, lo_z, hi_x, hi_z],
    )?;
    let _ = c.execute_batch("PRAGMA optimize;");
    Ok(n)
}

pub fn count(c: &Connection, world: &str) -> rusqlite::Result<i64> {
    c.query_row(
        "SELECT COUNT(*) FROM lods WHERE worldId = ?",
        [world],
        |r| r.get(0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("dhs-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d.join("data.sqlite")
    }

    #[test]
    fn roundtrip_trim_and_idempotent_migrations() {
        let p = tmp("roundtrip");
        let c = open(&p).unwrap();
        assert!(!exists(&c, "w", 1, 2).unwrap());
        let s = save(&c, "w", 1, 2, &[1, 2, 3], &[0, 0, 0, 0]).unwrap();
        assert!(exists(&c, "w", 1, 2).unwrap());
        assert_eq!(load(&c, "w", 1, 2).unwrap(), Some(s));
        assert_eq!(load(&c, "w", 9, 9).unwrap(), None);
        // REPLACE keeps one row
        save(&c, "w", 1, 2, &[9], &[]).unwrap();
        assert_eq!(count(&c, "w").unwrap(), 1);
        assert_eq!(load(&c, "w", 1, 2).unwrap().unwrap().data, [9]);
        for x in -3..=3 {
            save(&c, "w", x, 0, &[0], &[]).unwrap();
        }
        save(&c, "other", 50, 50, &[0], &[]).unwrap();
        // keep sections x in -1..=1, z in -1..=1: deletes x=-3,-2,2,3 and (1,2)
        assert_eq!(trim(&c, "w", -1, -1, 1, 1).unwrap(), 5);
        assert_eq!(count(&c, "w").unwrap(), 3);
        assert_eq!(count(&c, "other").unwrap(), 1, "another world is untouched");
        assert!(delete(&c, "w", 0, 0).unwrap());
        assert!(!delete(&c, "w", 0, 0).unwrap());
        drop(c);
        // opening again does not run a migration twice
        let c = open(&p).unwrap();
        assert_eq!(
            c.query_row("SELECT COUNT(*) FROM migrations", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            3
        );
        assert_eq!(count(&c, "w").unwrap(), 2);
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn a_database_of_the_java_plugin_opens_as_it_is() {
        // the schema of the live data.sqlite (2.4 GB, 7 worlds): migrations present, lods with version
        let p = tmp("java");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        {
            let c = Connection::open(&p).unwrap();
            c.execute_batch(
                "CREATE TABLE migrations (name STRING PRIMARY KEY, timestamp INTEGER);
                 CREATE TABLE lods (worldId STRING NOT NULL, x INTEGER NOT NULL, z INTEGER NOT NULL, data BLOB NOT NULL, beacons BLOB NOT NULL, timestamp INTEGER NOT NULL, version INT NULL, PRIMARY KEY (worldId, x, z));
                 INSERT INTO migrations VALUES ('CreateLodsTable', 1780481150), ('AddLodVersionColumn', 1780481151), ('DeleteLodsWithoutVersion', 1780481151);
                 INSERT INTO lods VALUES ('d1da8fe3-6275-4467-b593-4ea872d64c8a', 7, -31, x'0102', x'00000000', 1782068483, 2);",
            )
            .unwrap();
        }
        let c = open(&p).unwrap();
        let l = load(&c, "d1da8fe3-6275-4467-b593-4ea872d64c8a", 7, -31)
            .unwrap()
            .unwrap();
        assert_eq!((l.data, l.timestamp), (vec![1, 2], 1782068483));
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }
}
