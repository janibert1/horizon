//! Lossless, streaming, resumable CoreProtect table copy. Never opens the source for writing.
use crate::{
    config::Config,
    store::{self, Result, TABLES},
};
use rusqlite::{Connection, OptionalExtension, params, types::Value};
use std::path::Path;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
#[derive(Debug, Default)]
pub struct Progress {
    pub rows: usize,
    pub chunks: usize,
    pub complete: bool,
}
fn columns(c: &Connection, table: &str) -> Result<Vec<String>> {
    let mut q = c
        .prepare(&format!("PRAGMA table_info({table})"))
        .map_err(err)?;
    q.query_map([], |r| r.get::<_, String>(1))
        .map_err(err)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(err)
}
fn frozen_source(path: &Path) -> Result<()> {
    for suffix in ["-wal", "-journal"] {
        let mut name = path.as_os_str().to_os_string();
        name.push(suffix);
        if std::fs::metadata(Path::new(&name)).is_ok_and(|m| m.len() > 0) {
            return Err("source has a non-empty WAL/journal; create a consistent frozen SQLite backup first".into());
        }
    }
    Ok(())
}
#[derive(Debug, serde::Serialize)]
pub struct DryRun {
    pub source_bytes: u64,
    pub page_count: i64,
    pub page_size: i64,
    pub tables: Vec<TableSample>,
}
#[derive(Debug, serde::Serialize)]
pub struct TableSample {
    pub table: String,
    pub first_rowid: Option<i64>,
    pub last_rowid: Option<i64>,
    pub sampled_rows: usize,
    pub unsupported_metadata: usize,
}
/// Bounded first-row samples and schema verification, never creates a destination.
/// Rowid extents are NOT row counts and a sample is NOT a whole-history compatibility claim.
pub fn dry_run(source: &Path, sample: usize) -> Result<DryRun> {
    if sample == 0 || sample > 1000 {
        return Err("sample must be 1..1000".into());
    }
    frozen_source(source)?;
    let from = store::readonly(source)?;
    let expected = Connection::open_in_memory().map_err(err)?;
    expected
        .execute_batch(include_str!("../schema.sql"))
        .map_err(err)?;
    let mut out = DryRun {
        source_bytes: std::fs::metadata(source).map_err(err)?.len(),
        page_count: from
            .query_row("PRAGMA page_count", [], |r| r.get(0))
            .map_err(err)?,
        page_size: from
            .query_row("PRAGMA page_size", [], |r| r.get(0))
            .map_err(err)?,
        tables: Vec::new(),
    };
    for table in TABLES {
        let name = format!("co_{table}");
        if columns(&from, &name)? != columns(&expected, &name)? {
            return Err(format!("schema mismatch in {name}"));
        }
        let first = from
            .query_row(
                &format!("SELECT rowid FROM {name} ORDER BY rowid LIMIT 1"),
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(err)?;
        let last = from
            .query_row(
                &format!("SELECT rowid FROM {name} ORDER BY rowid DESC LIMIT 1"),
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(err)?;
        let rows: i64 = from
            .query_row(
                &format!("SELECT COUNT(*) FROM (SELECT rowid FROM {name} ORDER BY rowid LIMIT ?1)"),
                [sample as i64],
                |r| r.get(0),
            )
            .map_err(err)?;
        let mut unsupported = 0;
        if matches!(*table, "item" | "container") {
            let field = if *table == "item" { "data" } else { "metadata" };
            let mut q=from.prepare(&format!("SELECT m.material,length(v.{field}),CASE WHEN length(v.{field})<=1048576 THEN v.{field} END FROM (SELECT rowid,type,{field} FROM {name} ORDER BY rowid LIMIT ?1) v LEFT JOIN co_material_map m ON m.id=v.type WHERE v.{field} IS NOT NULL AND length(v.{field})>0 ORDER BY v.rowid")).map_err(err)?;
            let mut cur = q.query([sample as i64]).map_err(err)?;
            while let Some(row) = cur.next().map_err(err)? {
                let material: Option<String> = row.get(0).map_err(err)?;
                let bytes: Option<Vec<u8>> = row.get(2).map_err(err)?;
                if material
                    .as_deref()
                    .zip(bytes.as_deref())
                    .is_none_or(|(m, b)| crate::legacy::item(b, m).is_err())
                {
                    unsupported += 1;
                }
            }
        }
        out.tables.push(TableSample {
            table: name,
            first_rowid: first,
            last_rowid: last,
            sampled_rows: rows as usize,
            unsupported_metadata: unsupported,
        });
    }
    Ok(out)
}
/// Destination must be dedicated to this import; original rowids and dictionary ids are preserved.
/// Each transaction commits both its rows and checkpoint. Repeating a chunk cannot duplicate it.
pub fn copy(
    source: &Path,
    destination: &Path,
    batch: usize,
    max_chunks: usize,
) -> Result<Progress> {
    if batch == 0 || batch > 100000 {
        return Err("batch must be 1..100000".into());
    }
    let src = std::fs::canonicalize(source).map_err(err)?;
    if destination.exists() && std::fs::canonicalize(destination).map_err(err)? == src {
        return Err("source and destination must differ".into());
    }
    frozen_source(&src)?;
    #[cfg(unix)]
    if destination.exists() {
        use std::os::unix::fs::MetadataExt;
        let a = std::fs::metadata(&src).map_err(err)?;
        let b = std::fs::metadata(destination).map_err(err)?;
        if a.dev() == b.dev() && a.ino() == b.ino() {
            return Err("source and destination are the same file".into());
        }
    }
    let from = store::readonly(&src)?;
    from.execute_batch("BEGIN").map_err(err)?;
    let schema = Connection::open_in_memory().map_err(err)?;
    schema
        .execute_batch(include_str!("../schema.sql"))
        .map_err(err)?;
    for table in TABLES {
        let table = format!("co_{table}");
        if columns(&schema, &table)? != columns(&from, &table)? {
            return Err(format!(
                "schema mismatch in {table}; destination was not opened"
            ));
        }
    }
    let mut to = Connection::open(destination).map_err(err)?;
    store::initialize(&to, "co_")?;
    // A cutover snapshot must be frozen. Size + file identity detects accidental resume on another source.
    let meta = std::fs::metadata(&src).map_err(err)?;
    let modified = meta
        .modified()
        .map_err(err)?
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(err)?
        .as_nanos();
    let identity = format!("{}:{}:{modified}", src.display(), meta.len());
    let previous: Option<String> = to
        .query_row("SELECT source FROM co_horizon_import LIMIT 1", [], |r| {
            r.get(0)
        })
        .optional()
        .map_err(err)?;
    if previous.as_ref().is_some_and(|v| v != &identity) {
        return Err("source changed since checkpoint; use a frozen cutover snapshot".into());
    }
    if previous.is_none() {
        for table in TABLES {
            let n: i64 = to
                .query_row(&format!("SELECT COUNT(*) FROM co_{table}"), [], |r| {
                    r.get(0)
                })
                .map_err(err)?;
            if n > 0 {
                return Err(
                    "destination already contains history; import needs an empty database".into(),
                );
            }
        }
    }
    let mut progress = Progress::default();
    for table in TABLES {
        let table = format!("co_{table}");
        let wanted = columns(&to, &table)?;
        let actual = columns(&from, &table)?;
        if wanted != actual {
            return Err(format!(
                "schema mismatch in {table}; no columns or metadata are discarded"
            ));
        }
        let checkpoint:Option<(i64,bool)>=to.query_row("SELECT last_rowid,complete FROM co_horizon_import WHERE source=?1 AND table_name=?2",params![identity,table],|r|Ok((r.get(0)?,r.get(1)?))).optional().map_err(err)?;
        if checkpoint.is_some_and(|(_, done)| done) {
            continue;
        }
        let mut last = checkpoint.map_or(i64::MIN, |(r, _)| r);
        loop {
            if max_chunks > 0 && progress.chunks >= max_chunks {
                return Ok(progress);
            }
            let mut q = from
                .prepare(&format!(
                    "SELECT rowid,{} FROM {table} WHERE rowid>?1 ORDER BY rowid LIMIT ?2",
                    wanted.join(",")
                ))
                .map_err(err)?;
            let mapped = q
                .query_map(params![last, batch as i64], |r| {
                    (0..=wanted.len())
                        .map(|i| r.get::<_, Value>(i))
                        .collect::<std::result::Result<Vec<_>, _>>()
                })
                .map_err(err)?;
            let mut rows = Vec::new();
            let mut bytes = 0usize;
            let mut memory_limited = false;
            for row in mapped {
                let row = row.map_err(err)?;
                bytes += row
                    .iter()
                    .map(|v| match v {
                        Value::Blob(v) => v.len(),
                        Value::Text(v) => v.len(),
                        _ => 8,
                    })
                    .sum::<usize>();
                rows.push(row);
                if bytes >= 16 * 1024 * 1024 {
                    memory_limited = true;
                    break;
                }
            }
            let complete = !memory_limited && rows.len() < batch;
            let tx = to.transaction().map_err(err)?;
            {
                let placeholders = vec!["?"; wanted.len() + 1].join(",");
                let mut insert = tx
                    .prepare(&format!(
                        "INSERT INTO {table}(rowid,{}) VALUES({placeholders})",
                        wanted.join(",")
                    ))
                    .map_err(err)?;
                for row in &rows {
                    insert
                        .execute(rusqlite::params_from_iter(row))
                        .map_err(err)?;
                    if let Value::Integer(id) = row[0] {
                        last = id;
                    }
                }
            }
            tx.execute("INSERT INTO co_horizon_import(source,table_name,last_rowid,complete) VALUES(?1,?2,?3,?4) ON CONFLICT(source,table_name) DO UPDATE SET last_rowid=excluded.last_rowid,complete=excluded.complete",params![identity,table,last,complete]).map_err(err)?;
            frozen_source(&src)?;
            let current = std::fs::metadata(&src).map_err(err)?;
            if current.len() != meta.len()
                || current.modified().map_err(err)? != meta.modified().map_err(err)?
            {
                return Err("frozen source changed during import; chunk was not committed".into());
            }
            tx.commit().map_err(err)?;
            progress.rows += rows.len();
            progress.chunks += 1;
            if complete {
                break;
            }
        }
    }
    progress.complete = true;
    Ok(progress)
}
/// Open a copied/imported file using the identical schema; material ids are resolved at read time.
pub fn open_imported(path: &Path) -> Result<store::Store> {
    store::Store::open(path, None, Config::default())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn small_chunks_resume_preserve_ids_metadata_and_read_only_source() {
        let root = std::env::temp_dir().join(format!(
            "coreprotect-import-{}-{}",
            std::process::id(),
            crate::data::now()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let src = root.join("paper.db");
        let dst = root.join("horizon.db");
        let c = Connection::open(&src).unwrap();
        c.execute_batch(include_str!("../schema.sql")).unwrap();
        c.execute_batch("INSERT INTO co_material_map VALUES(1729,'minecraft:oak_stairs');INSERT INTO co_world VALUES(7,'world');INSERT INTO co_user VALUES(44,1,'Alex','abc');INSERT INTO co_blockdata_map VALUES(99,'facing=west');INSERT INTO co_block VALUES(100,44,7,1,70,2,1729,0,NULL,CAST('99' AS BLOB),0,0);INSERT INTO co_container VALUES(101,44,7,1,70,2,1729,0,2,X'aced0005',0,0);").unwrap();
        drop(c);
        let before = std::fs::read(&src).unwrap();
        let mut result = copy(&src, &dst, 1, 2).unwrap();
        assert!(!result.complete);
        for _ in 0..50 {
            result = copy(&src, &dst, 1, 2).unwrap();
            if result.complete {
                break;
            }
        }
        assert!(result.complete);
        assert_eq!(std::fs::read(&src).unwrap(), before);
        let mut db = open_imported(&dst).unwrap();
        let f = crate::params::Filter {
            actions: vec![crate::params::action("block").unwrap()],
            ..crate::params::Filter::new(200, Some("world"), None)
        };
        let r = db.lookup(&f, 10, 0).unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].actor, "Alex");
        assert_eq!(
            r[0].change,
            Some(crate::data::Change::Block {
                before: crate::data::Block {
                    state: "minecraft:oak_stairs[facing=west]".into(),
                    nbt: None
                },
                after: crate::data::Block::air()
            })
        );
        let bytes: Vec<u8> = db
            .conn
            .query_row("SELECT metadata FROM co_container", [], |r| r.get(0))
            .unwrap();
        assert_eq!(bytes, vec![0xac, 0xed, 0, 5]);
        assert_eq!(copy(&src, &dst, 1, 0).unwrap().rows, 0);
        assert!(copy(&src, &src, 1, 1).is_err());
        drop(db);
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod dry_run_tests {
    use super::*;
    #[test]
    fn preflight_is_read_only_and_refuses_active_journals_and_schema_mismatch() {
        let root = std::env::temp_dir().join(format!(
            "cp-dry-{}-{}",
            std::process::id(),
            crate::data::now()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let source = root.join("history.db");
        let c = Connection::open(&source).unwrap();
        c.execute_batch(include_str!("../schema.sql")).unwrap();
        c.execute_batch("INSERT INTO co_material_map VALUES(7,'minecraft:stone');INSERT INTO co_item VALUES(1,1,1,1,70,1,7,X'aced0005',2,0,0);").unwrap();
        drop(c);
        let before = std::fs::read(&source).unwrap();
        let report = dry_run(&source, 1).unwrap();
        let items = report.tables.iter().find(|t| t.table == "co_item").unwrap();
        assert_eq!(items.sampled_rows, 1);
        assert_eq!(items.unsupported_metadata, 1);
        assert_eq!(std::fs::read(&source).unwrap(), before);
        std::fs::write(root.join("history.db-wal"), [1, 2, 3]).unwrap();
        assert!(dry_run(&source, 1).is_err());
        assert!(copy(&source, &root.join("destination.db"), 10, 1).is_err());
        assert!(!root.join("destination.db").exists());
        std::fs::remove_file(root.join("history.db-wal")).unwrap();
        let c = Connection::open(&source).unwrap();
        c.execute_batch("ALTER TABLE co_item ADD COLUMN unrecognized INTEGER;")
            .unwrap();
        drop(c);
        assert!(copy(&source, &root.join("destination.db"), 10, 1).is_err());
        assert!(!root.join("destination.db").exists());
        std::fs::remove_dir_all(root).unwrap();
    }
}
