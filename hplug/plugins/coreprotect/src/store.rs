//! SQLite owns no game references. Every call below runs on the worker or offline importer.
use crate::{
    config::Config,
    data::*,
    params::{Action, Filter},
};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params, types::Value};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::Path,
    time::{Duration, Instant},
};
pub type Result<T> = std::result::Result<T, String>;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
pub const TABLES: &[&str] = &[
    "art_map",
    "block",
    "chat",
    "command",
    "container",
    "item",
    "database_lock",
    "entity",
    "entity_map",
    "material_map",
    "blockdata_map",
    "session",
    "sign",
    "skull",
    "user",
    "username_log",
    "version",
    "world",
];
const EXTRA:&str = "
CREATE INDEX IF NOT EXISTS co_horizon_entity_reference ON co_block(data) WHERE action=3;
CREATE TABLE IF NOT EXISTS co_horizon_history_flags(table_name TEXT, row_id INTEGER, rolled_back INTEGER, PRIMARY KEY(table_name,row_id));
CREATE TABLE IF NOT EXISTS co_horizon_change(id INTEGER PRIMARY KEY, payload TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS co_horizon_link(table_name TEXT NOT NULL, row_id INTEGER NOT NULL, change_id INTEGER NOT NULL, PRIMARY KEY(table_name,row_id));
CREATE INDEX IF NOT EXISTS co_horizon_link_change ON co_horizon_link(change_id);
CREATE TABLE IF NOT EXISTS co_horizon_operations(id INTEGER PRIMARY KEY, owner TEXT, created INTEGER, mode TEXT, state TEXT);
CREATE TABLE IF NOT EXISTS co_horizon_steps(operation INTEGER, sequence INTEGER, payload TEXT, applied INTEGER DEFAULT 0, PRIMARY KEY(operation,sequence));
CREATE TABLE IF NOT EXISTS co_horizon_import(source TEXT, table_name TEXT, last_rowid INTEGER, complete INTEGER, PRIMARY KEY(source,table_name));
";
#[derive(Default)]
struct Maps {
    ids: HashMap<(String, String), i64>,
}
pub struct Store {
    pub conn: Connection,
    pub history: Option<Connection>,
    pub config: Config,
    maps: Maps,
}
pub fn initialize(conn: &Connection, prefix: &str) -> Result<()> {
    conn.busy_timeout(Duration::from_millis(2000))
        .map_err(err)?;
    conn.execute_batch(
        "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON;",
    )
    .map_err(err)?;
    conn.execute_batch(&include_str!("../schema.sql").replace("co_", prefix))
        .map_err(err)?;
    conn.execute_batch(&EXTRA.replace("co_", prefix))
        .map_err(err)?;
    Ok(())
}
pub fn readonly(path: &Path) -> Result<Connection> {
    let c = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(err)?;
    c.busy_timeout(Duration::from_millis(250)).map_err(err)?;
    c.execute_batch("PRAGMA query_only=ON;").map_err(err)?;
    Ok(c)
}
impl Store {
    pub fn open(path: &Path, history: Option<&Path>, config: Config) -> Result<Self> {
        if let Some(p) = path.parent() {
            std::fs::create_dir_all(p).map_err(err)?;
        }
        if history.is_some_and(|h| {
            std::fs::canonicalize(h).ok() == std::fs::canonicalize(path).ok() && path.exists()
        }) {
            return Err("history must be a separate read-only database".into());
        }
        let conn = Connection::open(path).map_err(err)?;
        initialize(&conn, &config.string("table-prefix", "co_"))?;
        let history = history.map(readonly).transpose()?;
        Ok(Self {
            conn,
            history,
            config,
            maps: Maps::default(),
        })
    }
    pub fn memory() -> Result<Self> {
        let c = Config::default();
        let conn = Connection::open_in_memory().map_err(err)?;
        initialize(&conn, "co_")?;
        Ok(Self {
            conn,
            history: None,
            config: c,
            maps: Maps::default(),
        })
    }
    fn prefix(&self) -> String {
        self.config.string("table-prefix", "co_")
    }
    pub fn write_batch(&mut self, entries: &[Entry]) -> Result<usize> {
        let p = self.prefix();
        let tx = self.conn.transaction().map_err(err)?;
        let result = (|| {
            for e in entries {
                insert(&tx, &p, &mut self.maps, e)?;
            }
            Ok(entries.len())
        })();
        match result {
            Ok(n) => match tx.commit() {
                Ok(()) => Ok(n),
                Err(e) => {
                    self.maps.ids.clear();
                    Err(err(e))
                }
            },
            Err(e) => {
                self.maps.ids.clear();
                Err(e)
            }
        }
    }
    /// Every query has a SQLite VM instruction deadline, row limit and bounded material decoding.
    pub fn lookup(&mut self, f: &Filter, limit: usize, offset: usize) -> Result<Vec<Record>> {
        self.lookup_mode(f, limit, offset, QueryMode::Records)
    }
    fn lookup_mode(
        &mut self,
        f: &Filter,
        limit: usize,
        offset: usize,
        mode: QueryMode,
    ) -> Result<Vec<Record>> {
        let n = limit.checked_add(offset).ok_or("result window overflow")?;
        if n > self.config.max_rows() + 1000 {
            return Err("result window too large".into());
        }
        let mut rows = Vec::new();
        let prefix = self.prefix();
        for (source, conn) in
            std::iter::once((0, &mut self.conn)).chain(self.history.as_mut().map(|c| (1, c)))
        {
            let deadline = Instant::now() + Duration::from_millis(self.config.timeout_ms());
            conn.progress_handler(1000, Some(move || Instant::now() >= deadline))
                .map_err(err)?;
            let found = query(
                conn,
                &prefix,
                source,
                f,
                n,
                mode,
                QueryContext {
                    config: &self.config,
                    deadline,
                },
            );
            conn.progress_handler(0, None::<fn() -> bool>)
                .map_err(err)?;
            rows.extend(found?.0);
        }
        for row in rows.iter_mut().filter(|r| r.source == 1) {
            let flag:Option<i64>=self.conn.query_row(&format!("SELECT rolled_back FROM {}horizon_history_flags WHERE table_name=?1 AND row_id=?2",self.prefix()),params![row.table,row.rowid],|r|r.get(0)).optional().map_err(err)?;
            if let Some(flag) = flag {
                row.rolled_back = flag;
            }
        }
        rows.sort_by(|a, b| {
            b.time
                .cmp(&a.time)
                // Table-local rowids cannot order a container delta against a block change.
                // Native changes share the writer's monotonic journal id across every table.
                .then_with(|| match (a.change_id, b.change_id) {
                    (Some(a_id), Some(b_id)) if a.source == b.source => b_id.cmp(&a_id),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    _ => std::cmp::Ordering::Equal,
                })
                .then_with(|| b.rowid.cmp(&a.rowid))
                .then_with(|| a.source.cmp(&b.source))
                .then_with(|| a.table.cmp(&b.table))
        });
        Ok(rows.into_iter().skip(offset).take(limit).collect())
    }
    pub fn count(&mut self, f: &Filter) -> Result<usize> {
        let prefix = self.prefix();
        let timeout = self.config.timeout_ms();
        let mut total = 0;
        for (source, conn) in
            std::iter::once((0, &mut self.conn)).chain(self.history.as_mut().map(|c| (1, c)))
        {
            let deadline = Instant::now() + Duration::from_millis(timeout);
            conn.progress_handler(1000, Some(move || Instant::now() >= deadline))
                .map_err(err)?;
            let result = query(
                conn,
                &prefix,
                source,
                f,
                0,
                QueryMode::Count,
                QueryContext {
                    config: &self.config,
                    deadline,
                },
            );
            conn.progress_handler(0, None::<fn() -> bool>)
                .map_err(err)?;
            total += result?.1;
        }
        Ok(total)
    }
    pub fn plan(&mut self, f: &Filter, restore: bool) -> Result<Vec<Step>> {
        let rows = self.lookup(f, self.config.max_rows() + 1, 0)?;
        if rows.len() > self.config.max_rows() {
            return Err("operation exceeds horizon-max-operation-rows; narrow t:/r:/u:".into());
        }
        let mut seen = HashSet::new();
        let mut result = Vec::new();
        for mut row in rows {
            if !matches!(row.table.as_str(), "block" | "container" | "item" | "sign") {
                continue;
            }
            if row.table == "block" && row.action == 2 {
                continue;
            }
            let inventory = row.table == "item"
                || (row.table == "container"
                    && f.actions
                        .iter()
                        .any(|a| a.table == "container" && a.permission == "inventory"));
            if let Some(Change::EnderTransfer {
                withdrawn,
                stack,
                amount,
            }) = &row.change
            {
                row.change = Some(Change::Item {
                    added: *withdrawn,
                    stack: stack.clone(),
                    amount: *amount,
                });
            }
            let rollback_bit = if inventory { 2 } else { 1 };
            if (row.rolled_back & rollback_bit != 0) != restore {
                continue;
            }
            if inventory && row.table == "container" && !row.opaque_metadata {
                let template = match row.change.as_ref() {
                    Some(Change::Container { before, after, .. }) => {
                        let stack = if row.action == 1 { after } else { before };
                        stack.clone()
                    }
                    Some(Change::ContainerDelta { stack, .. }) => stack.clone(),
                    _ => None,
                }
                .unwrap_or_else(|| {
                    format!(
                        "{{id:{},count:1}}",
                        serde_json::to_string(&row.material).expect("material")
                    )
                });
                row.change = Some(Change::Item {
                    added: row.action == 0,
                    stack: template,
                    amount: row.detail.parse().map_err(err)?,
                });
            }
            let id = if inventory {
                format!("{}:{}:{}", row.source, row.table, row.rowid)
            } else {
                row.change_id
                    .map(|id| format!("{}:{id}", row.source))
                    .unwrap_or_else(|| format!("{}:{}:{}", row.source, row.table, row.rowid))
            };
            if seen.insert(id) {
                result.push(Step {
                    record: row,
                    reverse: !restore,
                    mark_rolled: None,
                    rollback_bit,
                });
            }
        }
        if restore {
            result.reverse();
        }
        Ok(result)
    }
    pub fn begin_operation(&self, owner: &str, mode: &str, steps: &[Step]) -> Result<i64> {
        let p = self.prefix();
        let tx = self.conn.unchecked_transaction().map_err(err)?;
        tx.execute(&format!("INSERT INTO {p}horizon_operations(owner,created,mode,state) VALUES(?1,?2,?3,'prepared')"),params![owner,now(),mode]).map_err(err)?;
        let id = tx.last_insert_rowid();
        for (n, step) in steps.iter().enumerate() {
            tx.execute(
                &format!(
                    "INSERT INTO {p}horizon_steps(operation,sequence,payload) VALUES(?1,?2,?3)"
                ),
                params![id, n as i64, serde_json::to_string(step).map_err(err)?],
            )
            .map_err(err)?;
        }
        tx.commit().map_err(err)?;
        Ok(id)
    }
    pub fn complete_step(&self, operation: i64, sequence: usize, applied: &Applied) -> Result<()> {
        let p = self.prefix();
        let tx = self.conn.unchecked_transaction().map_err(err)?;
        let r = &applied.step.record;
        // A history source is immutable. Its rollback state is an overlay in the writable DB.
        if r.source == 0 {
            let mask = if applied.step.rollback_bit == 2 { 2 } else { 1 };
            let value = if applied.step.mark_rolled.unwrap_or(applied.step.reverse) {
                mask
            } else {
                0
            };
            if let Some(id) = r.change_id.filter(|_| mask == 1) {
                let mut q = tx
                    .prepare(&format!(
                        "SELECT table_name,row_id FROM {p}horizon_link WHERE change_id=?1"
                    ))
                    .map_err(err)?;
                let links = q
                    .query_map([id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
                    .map_err(err)?
                    .collect::<std::result::Result<Vec<_>, _>>()
                    .map_err(err)?;
                for (table, rowid) in links {
                    if matches!(table.as_str(), "block" | "container" | "item") {
                        tx.execute(&format!("UPDATE {p}{table} SET rolled_back=(rolled_back & ~{mask})|?1 WHERE rowid=?2"),params![value,rowid]).map_err(err)?;
                    }
                }
            } else if matches!(r.table.as_str(), "block" | "container" | "item") {
                tx.execute(
                    &format!(
                        "UPDATE {p}{} SET rolled_back=(rolled_back & ~{mask})|?1 WHERE rowid=?2",
                        r.table
                    ),
                    params![value, r.rowid],
                )
                .map_err(err)?;
            }
        }
        if r.source == 1 {
            let mask = if applied.step.rollback_bit == 2 { 2 } else { 1 };
            let previous:Option<i64>=tx.query_row(&format!("SELECT rolled_back FROM {p}horizon_history_flags WHERE table_name=?1 AND row_id=?2"),params![r.table,r.rowid],|r|r.get(0)).optional().map_err(err)?;
            let value = (previous.unwrap_or(r.rolled_back) & !mask)
                | if applied.step.mark_rolled.unwrap_or(applied.step.reverse) {
                    mask
                } else {
                    0
                };
            tx.execute(&format!("INSERT INTO {p}horizon_history_flags(table_name,row_id,rolled_back) VALUES(?1,?2,?3) ON CONFLICT(table_name,row_id) DO UPDATE SET rolled_back=excluded.rolled_back"),params![r.table,r.rowid,value]).map_err(err)?;
        }
        tx.execute(&format!("UPDATE {p}horizon_steps SET applied=1,payload=?1 WHERE operation=?2 AND sequence=?3"),params![serde_json::to_string(applied).map_err(err)?,operation,sequence as i64]).map_err(err)?;
        tx.commit().map_err(err)?;
        Ok(())
    }
    pub fn finish_operation(&self, id: i64) -> Result<()> {
        self.conn
            .execute(
                &format!(
                    "UPDATE {}horizon_operations SET state='completed' WHERE id=?1",
                    self.prefix()
                ),
                [id],
            )
            .map_err(err)?;
        Ok(())
    }
    pub fn undo(&mut self, owner: &str) -> Result<Vec<Applied>> {
        let p = self.prefix();
        let deadline = Instant::now() + Duration::from_millis(self.config.timeout_ms());
        self.conn
            .progress_handler(1000, Some(move || Instant::now() >= deadline))
            .map_err(err)?;
        let result = (|| {
            let mut q = self.conn.prepare(&format!("SELECT payload FROM {p}horizon_steps WHERE applied=1 AND operation=(SELECT id FROM {p}horizon_operations WHERE owner=?1 AND state='completed' ORDER BY id DESC LIMIT 1) ORDER BY sequence DESC LIMIT ?2")).map_err(err)?;
            let mut rows = q
                .query(params![owner, (self.config.max_rows() + 1) as i64])
                .map_err(err)?;
            let mut applied = Vec::new();
            let mut bytes = 0usize;
            while let Some(row) = rows.next().map_err(err)? {
                if Instant::now() >= deadline {
                    return Err("undo query deadline reached".into());
                }
                if applied.len() >= self.config.max_rows() {
                    return Err("undo exceeds horizon-max-operation-rows".into());
                }
                // Check the SQLite value length before allocating a second copy for JSON decoding.
                let raw = row.get_ref(0).map_err(err)?.as_str().map_err(err)?;
                bytes = bytes.saturating_add(raw.len());
                if bytes > 33_554_432 {
                    return Err("undo result byte limit reached".into());
                }
                applied.push(serde_json::from_str(raw).map_err(err)?);
            }
            Ok(applied)
        })();
        self.conn
            .progress_handler(0, None::<fn() -> bool>)
            .map_err(err)?;
        result
    }
    /// Chunked purge deletes links/snapshots only for rows actually deleted, never VACUUMs on tick.
    pub fn purge(&mut self, f: &Filter, chunk: usize) -> Result<(usize, bool)> {
        let rows = self.lookup_mode(f, chunk, 0, QueryMode::Summary)?;
        let p = self.prefix();
        let tx = self.conn.unchecked_transaction().map_err(err)?;
        let mut deleted = 0;
        let mut entities = HashSet::new();
        for r in &rows {
            if r.source != 0 {
                return Err("purge cannot modify read-only history".into());
            }
            if !TABLES.contains(&r.table.as_str()) {
                return Err("invalid table".into());
            }
            if r.table == "block" && r.action == 3 {
                let id: Option<i64> = tx
                    .query_row(
                        &format!("SELECT data FROM {p}block WHERE rowid=?1"),
                        [r.rowid],
                        |r| r.get(0),
                    )
                    .map_err(err)?;
                if let Some(id) = id {
                    entities.insert(id);
                }
            }
            deleted += tx
                .execute(
                    &format!("DELETE FROM {p}{} WHERE rowid=?1", r.table),
                    [r.rowid],
                )
                .map_err(err)?;
            tx.execute(
                &format!("DELETE FROM {p}horizon_link WHERE table_name=?1 AND row_id=?2"),
                params![r.table, r.rowid],
            )
            .map_err(err)?;
        }
        for id in entities {
            tx.execute(&format!("DELETE FROM {p}entity WHERE id=?1 AND NOT EXISTS (SELECT 1 FROM {p}block WHERE action=3 AND data=?1)"),[id]).map_err(err)?;
        }
        for id in rows
            .iter()
            .filter_map(|r| r.change_id)
            .collect::<HashSet<_>>()
        {
            tx.execute(&format!("DELETE FROM {p}horizon_change WHERE id=?1 AND NOT EXISTS (SELECT 1 FROM {p}horizon_link WHERE change_id=?1)"),[id]).map_err(err)?;
        }
        tx.commit().map_err(err)?;
        Ok((deleted, rows.len() == chunk))
    }
}
fn map_id(
    c: &Connection,
    p: &str,
    m: &mut Maps,
    table: &str,
    column: &str,
    value: &str,
) -> Result<i64> {
    let key = (table.to_owned(), value.to_owned());
    if let Some(id) = m.ids.get(&key) {
        return Ok(*id);
    }
    let existing = c
        .query_row(
            &format!("SELECT id FROM {p}{table} WHERE {column}=?1 LIMIT 1"),
            [value],
            |r| r.get(0),
        )
        .optional()
        .map_err(err)?;
    let id = match existing {
        Some(i) => i,
        None => {
            let id = c
                .query_row(
                    &format!("SELECT COALESCE(MAX(id),0)+1 FROM {p}{table}"),
                    [],
                    |r| r.get::<_, i64>(0),
                )
                .map_err(err)?;
            if table == "user" {
                c.execute(
                    &format!("INSERT INTO {p}user(id,time,user,uuid) VALUES(?1,?2,?3,'')"),
                    params![id, now(), value],
                )
                .map_err(err)?;
            } else {
                c.execute(
                    &format!("INSERT INTO {p}{table}(id,{column}) VALUES(?1,?2)"),
                    params![id, value],
                )
                .map_err(err)?;
            }
            id
        }
    };
    m.ids.insert(key, id);
    Ok(id)
}
fn blockdata(c: &Connection, p: &str, m: &mut Maps, state: &str) -> Result<Option<Vec<u8>>> {
    let Some((_, props)) = state.split_once('[') else {
        return Ok(None);
    };
    let props = props.strip_suffix(']').ok_or("invalid block state")?;
    let ids = props
        .split(',')
        .filter(|s| !s.is_empty())
        .map(|v| map_id(c, p, m, "blockdata_map", "data", v).map(|id| id.to_string()))
        .collect::<Result<Vec<_>>>()?;
    Ok(Some(ids.join(",").into_bytes()))
}
fn insert(c: &Connection, p: &str, m: &mut Maps, e: &Entry) -> Result<()> {
    if let Change::Username { new, .. } = &e.change {
        let previous:Option<String>=c.query_row(&format!("SELECT user FROM {p}username_log WHERE uuid=?1 ORDER BY time DESC,id DESC LIMIT 1"),[e.actor.uuid.as_deref().unwrap_or("")],|r|r.get(0)).optional().map_err(err)?;
        if previous.is_some_and(|s| s.eq_ignore_ascii_case(new)) {
            return Ok(());
        }
    }
    let user = if let Some(uuid) = e.actor.uuid.as_deref().filter(|s| !s.is_empty()) {
        // Keep historical identities distinct when a name is later reused by another UUID.
        let key = ("user_uuid".into(), format!("{}\0{uuid}", e.actor.name));
        if let Some(id) = m.ids.get(&key) {
            *id
        } else {
            let existing:Option<i64>=c.query_row(&format!("SELECT id FROM {p}user WHERE user=?1 COLLATE NOCASE AND (uuid=?2 OR uuid='' OR uuid IS NULL) ORDER BY CASE WHEN uuid=?2 THEN 0 ELSE 1 END,id LIMIT 1"),params![e.actor.name,uuid],|r|r.get(0)).optional().map_err(err)?;
            let id = if let Some(id) = existing {
                c.execute(
                    &format!("UPDATE {p}user SET uuid=?1 WHERE id=?2"),
                    params![uuid, id],
                )
                .map_err(err)?;
                id
            } else {
                let id: i64 = c
                    .query_row(
                        &format!("SELECT COALESCE(MAX(id),0)+1 FROM {p}user"),
                        [],
                        |r| r.get(0),
                    )
                    .map_err(err)?;
                c.execute(
                    &format!("INSERT INTO {p}user(id,time,user,uuid) VALUES(?1,?2,?3,?4)"),
                    params![id, e.time, e.actor.name, uuid],
                )
                .map_err(err)?;
                id
            };
            m.ids.insert(key, id);
            id
        }
    } else {
        map_id(c, p, m, "user", "user", &e.actor.name)?
    };
    let world = map_id(c, p, m, "world", "world", world_alias(&e.world))?;
    c.execute(
        &format!("INSERT INTO {p}horizon_change(payload) VALUES(?1)"),
        [serde_json::to_string(&e.change).map_err(err)?],
    )
    .map_err(err)?;
    let id = c.last_insert_rowid();
    let [x, y, z] = e.pos;
    let link = |table: &str| -> Result<()> {
        c.execute(
            &format!("INSERT INTO {p}horizon_link(table_name,row_id,change_id) VALUES(?1,?2,?3)"),
            params![table, c.last_insert_rowid(), id],
        )
        .map_err(err)?;
        Ok(())
    };
    match &e.change {
        Change::Block { before, after } => {
            for (block, action) in [(before, 0), (after, 1)] {
                if block.is_air() {
                    continue;
                }
                let material = map_id(c, p, m, "material_map", "material", block.material())?;
                let data = blockdata(c, p, m, &block.state)?;
                c.execute(&format!("INSERT INTO {p}block(time,user,wid,x,y,z,type,data,meta,blockdata,action,rolled_back) VALUES(?1,?2,?3,?4,?5,?6,?7,0,NULL,?8,?9,0)"),params![e.time,user,world,x,y,z,material,data,action]).map_err(err)?;
                link("block")?;
            }
        }
        Change::Container { before, after, .. } => {
            let mut deltas = Vec::new();
            if let (Some(b), Some(a)) = (before, after) {
                if crate::snbt::identity(b) == crate::snbt::identity(a) {
                    let amount = stack_count(a) - stack_count(b);
                    if amount != 0 {
                        deltas.push((a, i64::from(amount > 0), amount.abs()));
                    }
                } else {
                    deltas.push((b, 0, stack_count(b)));
                    deltas.push((a, 1, stack_count(a)));
                }
            } else {
                if let Some(b) = before {
                    deltas.push((b, 0, stack_count(b)));
                }
                if let Some(a) = after {
                    deltas.push((a, 1, stack_count(a)));
                }
            }
            for (stack, action, amount) in deltas {
                let item = stack_material(stack);
                let material = map_id(c, p, m, "material_map", "material", &item)?;
                c.execute(&format!("INSERT INTO {p}container(time,user,wid,x,y,z,type,data,amount,metadata,action,rolled_back) VALUES(?1,?2,?3,?4,?5,?6,?7,0,?8,NULL,?9,0)"),params![e.time,user,world,x,y,z,material,amount,action]).map_err(err)?;
                link("container")?;
            }
        }
        Change::ContainerDelta { .. }
        | Change::ContainerInventory { .. }
        | Change::PlayerInventory { .. }
        | Change::PlayerInventoryPair { .. } => {
            return Err("operation-only snapshot cannot be logged as a new event".into());
        }
        Change::Entity { kind, placed, .. } => {
            let (table, column) = if *placed {
                ("material_map", "material")
            } else {
                ("entity_map", "entity")
            };
            let t = map_id(c, p, m, table, column, kind)?;
            let action = if *placed { 1 } else { 3 };
            c.execute(&format!("INSERT INTO {p}block(time,user,wid,x,y,z,type,data,meta,blockdata,action,rolled_back) VALUES(?1,?2,?3,?4,?5,?6,?7,0,NULL,NULL,?8,0)"),params![e.time,user,world,x,y,z,t,action]).map_err(err)?;
            link("block")?;
        }
        Change::Chat(text) | Change::Command(text) => {
            let table = if matches!(e.change, Change::Chat(_)) {
                "chat"
            } else {
                "command"
            };
            c.execute(&format!("INSERT INTO {p}{table}(time,user,wid,x,y,z,message) VALUES(?1,?2,?3,?4,?5,?6,?7)"),params![e.time,user,world,x,y,z,text]).map_err(err)?;
            link(table)?;
        }
        Change::Session(login) => {
            c.execute(&format!("INSERT INTO {p}session(time,user,wid,x,y,z,action) VALUES(?1,?2,?3,?4,?5,?6,?7)"),params![e.time,user,world,x,y,z,i64::from(*login)]).map_err(err)?;
            link("session")?;
        }
        Change::Sign { front, lines } => {
            let mut v = lines.clone();
            v.resize(8, String::new());
            c.execute(&format!("INSERT INTO {p}sign(time,user,wid,x,y,z,action,color,color_secondary,data,waxed,face,line_1,line_2,line_3,line_4,line_5,line_6,line_7,line_8) VALUES(?1,?2,?3,?4,?5,?6,1,0,0,0,0,?7,?8,?9,?10,?11,?12,?13,?14,?15)"),params![e.time,user,world,x,y,z,i64::from(!front),v[0],v[1],v[2],v[3],v[4],v[5],v[6],v[7]]).map_err(err)?;
            link("sign")?;
        }
        Change::Interaction(mat) => {
            let t = map_id(c, p, m, "material_map", "material", mat)?;
            c.execute(
                &format!("INSERT INTO {p}block VALUES(?1,?2,?3,?4,?5,?6,?7,0,NULL,NULL,2,0)"),
                params![e.time, user, world, x, y, z, t],
            )
            .map_err(err)?;
            link("block")?;
        }
        Change::Item {
            added,
            stack,
            amount,
        }
        | Change::EnderTransfer {
            withdrawn: added,
            stack,
            amount,
        } => {
            let t = map_id(c, p, m, "material_map", "material", &stack_material(stack))?;
            c.execute(
                &format!("INSERT INTO {p}item VALUES(?1,?2,?3,?4,?5,?6,?7,NULL,?8,?9,0)"),
                params![
                    e.time,
                    user,
                    world,
                    x,
                    y,
                    z,
                    t,
                    amount,
                    if matches!(&e.change, Change::EnderTransfer { .. }) {
                        if *added { 4i64 } else { 5i64 }
                    } else if *added {
                        3i64
                    } else {
                        2i64
                    }
                ],
            )
            .map_err(err)?;
            link("item")?;
        }
        Change::Username { new, .. } => {
            c.execute(
                &format!("INSERT INTO {p}username_log(time,uuid,user) VALUES(?1,?2,?3)"),
                params![e.time, e.actor.uuid.as_deref().unwrap_or(""), new],
            )
            .map_err(err)?;
            link("username_log")?;
        }
    }
    Ok(())
}
// SNBT strings are kept intact in the extension. These parsers only populate vanilla summary columns.
fn stack_material(s: &str) -> String {
    crate::snbt::item(s)
}
fn stack_count(s: &str) -> i64 {
    crate::snbt::count(s)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum QueryMode {
    Records,
    Summary,
    Count,
}
struct QueryContext<'a> {
    config: &'a Config,
    deadline: Instant,
}
fn query(
    c: &Connection,
    p: &str,
    source: usize,
    f: &Filter,
    limit: usize,
    mode: QueryMode,
    context: QueryContext<'_>,
) -> Result<(Vec<Record>, usize)> {
    let QueryContext { config, deadline } = context;
    let extension = c
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
            [format!("{p}horizon_link")],
            |r| r.get::<_, bool>(0),
        )
        .map_err(err)?;
    let mut actions: BTreeMap<&str, Vec<&Action>> = BTreeMap::new();
    for a in &f.actions {
        actions.entry(&a.table).or_default().push(a);
    }
    let mut rows = Vec::new();
    let mut count = 0usize;
    let mut owned_bytes = 0usize;
    for (table, actions) in actions {
        if Instant::now() >= deadline {
            return Err("CoreProtect query deadline reached; narrow parameters".into());
        }
        if !TABLES.contains(&table) {
            return Err("invalid action table".into());
        }
        let username = table == "username_log";
        let has_action = matches!(table, "block" | "container" | "item" | "session" | "sign");
        let has_material = matches!(table, "block" | "container" | "item");
        if !has_material && !f.include.is_empty() {
            continue;
        }
        let mat = if table == "block" {
            "COALESCE(CASE WHEN v.action=3 THEN em.entity ELSE m.material END,'')".to_owned()
        } else if has_material {
            "COALESCE(m.material,'')".into()
        } else {
            "''".into()
        };
        let detail = if mode == QueryMode::Summary {
            "''"
        } else {
            match table {
                "chat" | "command" => "COALESCE(v.message,'')",
                "container" => "CAST(COALESCE(v.amount,0) AS TEXT)",
                "sign" => {
                    "COALESCE(v.line_1,'')||' | '||COALESCE(v.line_2,'')||' | '||COALESCE(v.line_3,'')||' | '||COALESCE(v.line_4,'')||' | '||COALESCE(v.line_5,'')||' | '||COALESCE(v.line_6,'')||' | '||COALESCE(v.line_7,'')||' | '||COALESCE(v.line_8,'')"
                }
                "username_log" => "COALESCE(v.uuid,'')",
                _ => "''",
            }
        };
        let (world, coords) = if username {
            ("''", "0,0,0")
        } else {
            "COALESCE(w.world,'')".pipe(|w| (w, "v.x,v.y,v.z"))
        };
        let action = if has_action {
            "COALESCE(v.action,0)"
        } else {
            "0"
        };
        let rolled = if matches!(table, "block" | "container" | "item") {
            "COALESCE(v.rolled_back,0)"
        } else {
            "0"
        };
        let data = if table == "block" && mode == QueryMode::Records {
            "CAST(v.blockdata AS BLOB)"
        } else {
            "NULL"
        };
        let opaque = match table {
            "block" => "(v.meta IS NOT NULL AND length(v.meta)>0)",
            "container" => "(v.metadata IS NOT NULL AND length(v.metadata)>0)",
            "item" => "(v.data IS NOT NULL AND length(v.data)>0)",
            _ => "0",
        };
        let extcols = if extension && mode == QueryMode::Records {
            "l.change_id,h.payload"
        } else if extension {
            "l.change_id,NULL"
        } else {
            "NULL,NULL"
        };
        let metadata = if mode != QueryMode::Records {
            "NULL".to_owned()
        } else {
            match table {
            "container" => "CASE WHEN length(v.metadata)<=1048576 THEN v.metadata END",
            "item" => "CASE WHEN length(v.data)<=1048576 THEN v.data END",
            "block" => "CASE WHEN v.action=3 THEN (SELECT CASE WHEN length(e.data)<=1048576 THEN e.data END FROM ENTITY_TABLE e WHERE e.id=v.data) ELSE CASE WHEN length(v.meta)<=1048576 THEN v.meta END END",
            _ => "NULL",
        }.replace("ENTITY_TABLE", &format!("{p}entity"))
        };
        let mut sql = format!(
            "SELECT v.rowid,v.time,{}, {world},{coords},{action},{mat},{detail},{rolled},{data},{opaque},{extcols},{metadata},{} FROM {p}{table} v ",
            if username {
                "v.user"
            } else {
                "COALESCE(u.user,'#unknown')"
            },
            if username { "v.uuid" } else { "u.uuid" }
        );
        if !username {
            sql.push_str(&format!(
                "LEFT JOIN {p}user u ON u.id=v.user LEFT JOIN {p}world w ON w.id=v.wid "
            ));
        }
        if has_material {
            sql.push_str(&format!("LEFT JOIN {p}material_map m ON m.id=v.type "));
        }
        if table == "block" {
            sql.push_str(&format!(
                "LEFT JOIN {p}entity_map em ON em.id=v.type AND v.action=3 "
            ));
        }
        if extension {
            sql.push_str(&format!("LEFT JOIN {p}horizon_link l ON l.table_name='{table}' AND l.row_id=v.rowid LEFT JOIN {p}horizon_change h ON h.id=l.change_id "));
        }
        sql.push_str("WHERE v.time>=? AND v.time<=? ");
        let mut values = vec![Value::Integer(f.since), Value::Integer(f.until)];
        if !username {
            if let Some(w) = &f.world {
                sql.push_str("AND v.wid IN (SELECT id FROM ");
                sql.push_str(&format!("{p}world WHERE world=? COLLATE NOCASE) "));
                values.push(Value::Text(w.clone()));
            }
            if let Some((lo, hi)) = f.bounds {
                for (i, col) in ["x", "y", "z"].iter().enumerate() {
                    sql.push_str(&format!("AND v.{col} BETWEEN ? AND ? "));
                    values.push(Value::Integer(i64::from(lo[i])));
                    values.push(Value::Integer(i64::from(hi[i])));
                }
            }
            if let (Some(center), Some(radius)) = (f.center, f.radius) {
                for (i, col) in ["x", "y", "z"].iter().enumerate() {
                    if radius[i] < 0 {
                        continue;
                    }
                    sql.push_str(&format!("AND v.{col} BETWEEN ? AND ? "));
                    values.push(Value::Integer(i64::from(center[i]) - i64::from(radius[i])));
                    values.push(Value::Integer(i64::from(center[i]) + i64::from(radius[i])));
                }
            }
        }
        for (list, negative) in [(&f.users, false), (&f.not_users, true)] {
            if list.is_empty() {
                continue;
            }
            let user_col = if username { "v.user" } else { "u.user" };
            sql.push_str(if negative { "AND NOT (" } else { "AND (" });
            for (i, user) in list.iter().enumerate() {
                if i > 0 {
                    sql.push_str(" OR ");
                }
                if username {
                    sql.push_str(&format!(
                        "{user_col}=? COLLATE NOCASE OR v.uuid=? COLLATE NOCASE"
                    ));
                } else {
                    sql.push_str(&format!(
                        "{user_col}=? COLLATE NOCASE OR COALESCE(u.uuid,'')=? COLLATE NOCASE OR (COALESCE(u.uuid,'')<>'' AND u.uuid IN (SELECT uuid FROM {p}user WHERE user=? COLLATE NOCASE))"
                    ));
                }
                values.push(Value::Text(user.clone()));
                values.push(Value::Text(user.clone()));
                if !username {
                    values.push(Value::Text(user.clone()));
                }
            }
            sql.push_str(") ");
        }
        if has_action {
            sql.push_str("AND (");
            for (i, a) in actions.iter().enumerate() {
                if i > 0 {
                    sql.push_str(" OR ");
                }
                if let Some(code) = a.code {
                    if table == "item" {
                        sql.push_str(if code == 1 {
                            if a.permission == "inventory" {
                                "v.action IN (0,3,4,10,12)"
                            } else {
                                "v.action IN (1,3,5,10,12)"
                            }
                        } else {
                            if a.permission == "inventory" {
                                "v.action IN (1,2,5,6,7,8,9,11)"
                            } else {
                                "v.action IN (0,2,4,6,7,8,9,11)"
                            }
                        });
                    } else {
                        sql.push_str("v.action=?");
                        values.push(Value::Integer(code));
                    }
                } else if table == "block" {
                    sql.push_str("v.action IN (0,1)");
                } else {
                    sql.push_str("1=1");
                }
            }
            sql.push_str(") ");
        }
        if has_material {
            for (list, negative) in [(&f.include, false), (&f.exclude, true)] {
                if list.is_empty() {
                    continue;
                }
                sql.push_str(&format!(
                    "AND {mat} {}IN ({}) ",
                    if negative { "NOT " } else { "" },
                    vec!["?"; list.len()].join(",")
                ));
                values.extend(list.iter().cloned().map(Value::Text));
            }
        }
        if mode == QueryMode::Count {
            count += c
                .query_row(
                    &format!("SELECT COUNT(*) FROM ({sql})"),
                    rusqlite::params_from_iter(values),
                    |r| r.get::<_, i64>(0),
                )
                .map_err(err)? as usize;
            continue;
        }
        sql.push_str("ORDER BY v.time DESC,v.rowid DESC LIMIT ?");
        values.push(Value::Integer(limit as i64));
        let mut stmt = c.prepare(&sql).map_err(err)?;
        let mut cursor = stmt
            .query(rusqlite::params_from_iter(values))
            .map_err(err)?;
        let mut props: HashMap<i64, String> = HashMap::new();
        while let Some(r) = cursor.next().map_err(err)? {
            if Instant::now() >= deadline {
                return Err("CoreProtect query/decode deadline reached; narrow parameters".into());
            }
            let mut record = Record {
                source,
                table: table.into(),
                rowid: r.get(0).map_err(err)?,
                time: r.get(1).map_err(err)?,
                actor: r.get(2).map_err(err)?,
                actor_uuid: r.get(16).map_err(err)?,
                world: r.get(3).map_err(err)?,
                pos: [
                    r.get(4).map_err(err)?,
                    r.get(5).map_err(err)?,
                    r.get(6).map_err(err)?,
                ],
                action: r.get(7).map_err(err)?,
                material: r.get(8).map_err(err)?,
                detail: r.get(9).map_err(err)?,
                rolled_back: r.get(10).map_err(err)?,
                opaque_metadata: r.get(12).map_err(err)?,
                change_id: None,
                change: None,
            };
            // Columns 13/14 are extension id/payload (see SELECT layout).
            record.change_id = r.get(13).map_err(err)?;
            let payload: Option<String> = r.get(14).map_err(err)?;
            owned_bytes = owned_bytes.saturating_add(
                payload.as_ref().map_or(0, String::len)
                    + record.detail.len()
                    + record.actor.len()
                    + record.world.len()
                    + record.material.len()
                    + std::mem::size_of::<Record>(),
            );
            if owned_bytes > 33_554_432 {
                return Err("CoreProtect query byte limit reached; narrow parameters".into());
            }
            record.change = payload
                .map(|c| serde_json::from_str(&c).map_err(err))
                .transpose()?;
            if mode == QueryMode::Summary {
                rows.push(record);
                continue;
            }
            if record.change.is_none() && table == "item" {
                let converted = if record.opaque_metadata {
                    let bytes: Option<Vec<u8>> = r.get(15).map_err(err)?;
                    bytes
                        .as_deref()
                        .ok_or_else(|| "metadata exceeds conversion bound".to_owned())
                        .and_then(|b| crate::legacy::item(b, &record.material))
                } else {
                    Ok(format!(
                        "{{id:{},count:1}}",
                        serde_json::to_string(&record.material).expect("material")
                    ))
                };
                match converted {
                    Ok(stack) => {
                        let amount: i64 = c
                            .query_row(
                                &format!("SELECT amount FROM {p}item WHERE rowid=?1"),
                                [record.rowid],
                                |r| r.get(0),
                            )
                            .map_err(err)?;
                        record.change = Some(Change::Item {
                            added: matches!(record.action, 0 | 3 | 4 | 10 | 12),
                            stack,
                            amount: u32::try_from(amount).map_err(err)?,
                        });
                        record.opaque_metadata = false;
                    }
                    Err(reason) => record
                        .detail
                        .push_str(&format!(" [metadata retained: {reason}]")),
                }
            }
            if record.change.is_none() && table == "container" && !record.opaque_metadata {
                let amount = record.detail.parse::<u32>().map_err(err)?;
                record.change = Some(Change::ContainerDelta {
                    material: record.material.clone(),
                    amount,
                    added: record.action == 1,
                    stack: None,
                });
            }
            if record.change.is_none() && table == "container" && record.opaque_metadata {
                let bytes: Option<Vec<u8>> = r.get(15).map_err(err)?;
                let converted = bytes
                    .as_deref()
                    .ok_or("metadata exceeds conversion bound")
                    .map_err(str::to_owned)
                    .and_then(|b| crate::legacy::item(b, &record.material));
                match converted {
                    Ok(stack) => {
                        record.change = Some(Change::ContainerDelta {
                            material: record.material.clone(),
                            amount: record.detail.parse().map_err(err)?,
                            added: record.action == 1,
                            stack: Some(stack),
                        });
                        record.opaque_metadata = false;
                    }
                    Err(reason) => record
                        .detail
                        .push_str(&format!(" [metadata retained: {reason}]")),
                }
            }
            if record.change.is_none() && table == "block" && record.action == 3 {
                record.opaque_metadata = true;
                let bytes: Option<Vec<u8>> = r.get(15).map_err(err)?;
                let converted = bytes
                    .as_deref()
                    .ok_or("missing/oversized historical entity data")
                    .map_err(str::to_owned)
                    .and_then(|b| {
                        crate::legacy::entity_with_owner(b, &record.material, |name| {
                            config.owner_uuid(name)
                        })
                    });
                match converted {
                    Ok(nbt) => {
                        record.change = Some(Change::Entity {
                            placed: false,
                            kind: record.material.clone(),
                            uuid: crate::legacy::entity_uuid(
                                &record.world,
                                record.rowid,
                                record.time,
                                &record.material,
                            ),
                            nbt,
                        });
                        record.opaque_metadata = false;
                    }
                    Err(reason) => record
                        .detail
                        .push_str(&format!(" [metadata retained: {reason}]")),
                }
            }
            if record.change.is_none() && table == "block" && record.action < 2 {
                let bytes: Option<Vec<u8>> = r.get(11).map_err(err)?;
                let mut state = record.material.clone();
                let mut state_mappable = true;
                if let Some(bytes) = bytes {
                    let text = std::str::from_utf8(&bytes).map_err(err)?;
                    let mut pairs = Vec::new();
                    for id in text.split(',').filter(|s| !s.is_empty()) {
                        if Instant::now() >= deadline {
                            return Err("block-state mapping deadline reached".into());
                        }
                        let id = id.parse::<i64>().map_err(err)?;
                        let pair = if let Some(pair) = props.get(&id) {
                            pair.clone()
                        } else {
                            let pair: String = c
                                .query_row(
                                    &format!("SELECT data FROM {p}blockdata_map WHERE id=?1"),
                                    [id],
                                    |r| r.get(0),
                                )
                                .map_err(err)?;
                            props.insert(id, pair.clone());
                            pair
                        };
                        if !pair.contains('=') {
                            record.opaque_metadata = true;
                            state_mappable = false;
                        }
                        pairs.push(pair);
                    }
                    if !pairs.is_empty() {
                        state = format!("{state}[{}]", pairs.join(","));
                    }
                }
                let mut block = Block { state, nbt: None };
                if record.opaque_metadata {
                    let bytes: Option<Vec<u8>> = r.get(15).map_err(err)?;
                    match bytes
                        .as_deref()
                        .ok_or("missing/oversized block metadata")
                        .map_err(str::to_owned)
                        .and_then(|b| crate::legacy::block(b, &record.material))
                    {
                        Ok(nbt) if state_mappable => {
                            block.nbt = Some(nbt);
                            record.opaque_metadata = false;
                        }
                        Ok(_) => {}
                        Err(reason) => record
                            .detail
                            .push_str(&format!(" [metadata retained: {reason}]")),
                    }
                }
                record.change = Some(if record.action == 0 {
                    Change::Block {
                        before: block,
                        after: Block::air(),
                    }
                } else {
                    Change::Block {
                        before: Block::air(),
                        after: block,
                    }
                });
            }
            owned_bytes =
                owned_bytes.saturating_add(record.change.as_ref().map_or(0, Change::bytes));
            if owned_bytes > 33_554_432 {
                return Err("decoded result byte limit reached; narrow parameters".into());
            }
            if Instant::now() >= deadline {
                return Err("metadata decoding deadline reached; narrow parameters".into());
            }
            rows.push(record);
        }
    }
    Ok((rows, count))
}
// Avoid dependencies for a one-expression tuple construction.
trait Pipe: Sized {
    fn pipe<R>(self, f: impl FnOnce(Self) -> R) -> R {
        f(self)
    }
}
impl<T> Pipe for T {}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_changes_keep_commit_order_across_tables_within_one_second() {
        let mut db = Store::memory().unwrap();
        let mut entries = (0..80)
            .map(|x| Entry {
                time: 100,
                actor: Actor {
                    name: "Tester".into(),
                    uuid: None,
                },
                world: "world".into(),
                pos: [x, 64, 0],
                change: Change::Block {
                    before: Block::air(),
                    after: Block {
                        state: "minecraft:stone".into(),
                        nbt: None,
                    },
                },
            })
            .collect::<Vec<_>>();
        entries.push(Entry {
            time: 100,
            actor: Actor {
                name: "Tester".into(),
                uuid: None,
            },
            world: "world".into(),
            pos: [3, 64, 0],
            change: Change::Container {
                slot: 0,
                before: None,
                after: Some("{id: minecraft:diamond, count: 3}".into()),
            },
        });
        db.write_batch(&entries).unwrap();
        let filter = Filter {
            actions: vec![
                crate::params::action("block").unwrap(),
                crate::params::action("container").unwrap(),
            ],
            ..Filter::new(200, Some("world"), None)
        };
        let rows = db.lookup(&filter, 2, 0).unwrap();
        assert_eq!(rows[0].table, "container");
        assert_eq!(rows[1].pos, [79, 64, 0]);
        assert_eq!(
            db.plan(&filter, false).unwrap()[0].record.table,
            "container"
        );
    }
    #[test]
    fn compatible_log_lookup_and_rollback_flags() {
        let mut db = Store::memory().unwrap();
        let entry = Entry {
            time: 100,
            actor: Actor {
                name: "Alex".into(),
                uuid: Some("abc".into()),
            },
            world: "minecraft:overworld".into(),
            pos: [3, 70, -5],
            change: Change::Block {
                before: Block {
                    state: "minecraft:oak_stairs[facing=west,waterlogged=false]".into(),
                    nbt: None,
                },
                after: Block {
                    state: "minecraft:stone".into(),
                    nbt: None,
                },
            },
        };
        db.write_batch(&[entry]).unwrap();
        let f = Filter::new(200, Some("world"), Some([3, 70, -5]));
        let mut f = Filter {
            actions: vec![crate::params::action("block").unwrap()],
            ..f
        };
        f.users = vec!["Alex".into()];
        let rows = db.lookup(&f, 10, 0).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].world, "world");
        let steps = db.plan(&f, false).unwrap();
        assert_eq!(steps.len(), 1);
        let op = db.begin_operation("Tester", "rollback", &steps).unwrap();
        let step = steps[0].clone();
        let change = step.record.change.clone().unwrap();
        db.complete_step(
            op,
            0,
            &Applied {
                step,
                before: change.clone(),
                after: change,
            },
        )
        .unwrap();
        db.finish_operation(op).unwrap();
        assert!(db.plan(&f, false).unwrap().is_empty());
        assert_eq!(db.plan(&f, true).unwrap().len(), 1);
        assert_eq!(db.undo("Tester").unwrap().len(), 1);
        // Old journals can exceed a newly lowered operation limit. Refuse the entire undo,
        // rather than returning an incomplete plan or retaining unbounded decoded history.
        db.conn.execute("INSERT INTO co_horizon_steps SELECT operation,1,payload,applied FROM co_horizon_steps WHERE operation=?1 AND sequence=0", [op]).unwrap();
        db.config.values.insert(
            "horizon-max-operation-rows".into(),
            yaml_rust2::Yaml::Integer(1),
        );
        assert!(db.undo("Tester").unwrap_err().contains("operation-rows"));
        db.config.values.insert(
            "horizon-max-operation-rows".into(),
            yaml_rust2::Yaml::Integer(2),
        );
        assert_eq!(db.undo("Tester").unwrap().len(), 2);
        f.users = vec!["Alex' OR 1=1 --".into()];
        assert!(db.lookup(&f, 10, 0).unwrap().is_empty());
    }
}

#[cfg(test)]
mod history_tests {
    use super::*;
    #[test]
    fn immutable_history_uses_writable_rollback_overlay() {
        let root = std::env::temp_dir().join(format!("co-history-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let src = root.join("paper.db");
        {
            let c = Connection::open(&src).unwrap();
            c.execute_batch(include_str!("../schema.sql")).unwrap();
            c.execute_batch("INSERT INTO co_user VALUES(9,1,'HistoryUser','uuid');INSERT INTO co_world VALUES(7,'world');INSERT INTO co_material_map VALUES(99,'minecraft:stone');INSERT INTO co_block VALUES(100,9,7,1,64,2,99,0,NULL,NULL,1,0);").unwrap();
        }
        let bytes = std::fs::read(&src).unwrap();
        let mut db = Store::open(&root.join("new.db"), Some(&src), Config::default()).unwrap();
        let f = Filter {
            actions: vec![crate::params::action("block").unwrap()],
            ..Filter::new(200, Some("world"), None)
        };
        let steps = db.plan(&f, false).unwrap();
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].record.source, 1);
        let op = db.begin_operation("Tester", "rollback", &steps).unwrap();
        let step = steps[0].clone();
        let change = step.record.change.clone().unwrap();
        db.complete_step(
            op,
            0,
            &Applied {
                step,
                before: change.clone(),
                after: change,
            },
        )
        .unwrap();
        db.finish_operation(op).unwrap();
        assert!(db.plan(&f, false).unwrap().is_empty());
        assert_eq!(db.plan(&f, true).unwrap().len(), 1);
        assert_eq!(std::fs::read(&src).unwrap(), bytes);
        assert!(db.purge(&f, 10).is_err());
        assert_eq!(std::fs::read(&src).unwrap(), bytes);
        drop(db);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn pagination_count_and_chunked_purge_keep_newer_records() {
        let mut db = Store::memory().unwrap();
        let entries = (1..=10)
            .map(|i| Entry {
                time: i,
                actor: Actor {
                    name: "Tester".into(),
                    uuid: None,
                },
                world: "world".into(),
                pos: [0, 64, 0],
                change: Change::Chat(i.to_string()),
            })
            .collect::<Vec<_>>();
        db.write_batch(&entries).unwrap();
        let mut f = Filter {
            actions: vec![crate::params::action("chat").unwrap()],
            ..Filter::new(20, Some("world"), None)
        };
        let first = db.lookup(&f, 7, 0).unwrap();
        let second = db.lookup(&f, 7, 7).unwrap();
        assert_eq!(
            first.iter().map(|r| r.time).collect::<Vec<_>>(),
            vec![10, 9, 8, 7, 6, 5, 4]
        );
        assert_eq!(
            second.iter().map(|r| r.time).collect::<Vec<_>>(),
            vec![3, 2, 1]
        );
        assert_eq!(db.count(&f).unwrap(), 10);
        f.until = 3;
        assert_eq!(db.purge(&f, 2).unwrap(), (2, true));
        assert_eq!(db.purge(&f, 2).unwrap(), (1, false));
        f.until = 20;
        assert_eq!(db.count(&f).unwrap(), 7);
    }
}

#[cfg(test)]
mod metadata_tests {
    use super::*;
    #[test]
    fn legacy_lookup_converts_known_metadata_without_modifying_blobs() {
        let mut db = Store::memory().unwrap();
        db.conn.execute_batch("INSERT INTO co_user VALUES(1,0,'Fixture',''); INSERT INTO co_world VALUES(1,'world'); INSERT INTO co_material_map VALUES(1,'minecraft:diamond_sword'); INSERT INTO co_entity_map VALUES(1,'minecraft:sheep');").unwrap();
        let item = include_bytes!("../tests/fixtures/item-meta.bin").to_vec();
        let entity = include_bytes!("../tests/fixtures/sheep.bin").to_vec();
        db.conn
            .execute(
                "INSERT INTO co_container VALUES(42,1,1,1,64,1,1,0,1,?1,1,0)",
                [&item],
            )
            .unwrap();
        db.conn
            .execute("INSERT INTO co_entity VALUES(99,42,?1)", [&entity])
            .unwrap();
        db.conn
            .execute_batch("INSERT INTO co_block VALUES(42,1,1,2,64,1,1,99,NULL,NULL,3,0)")
            .unwrap();
        let words = ["t:1h", "r:#global", "a:container,kill"].map(str::to_owned);
        let filter = Filter::parse(&words, 43, None, None, &db.config, false).unwrap();
        let rows = db.lookup(&filter, 10, 0).unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|r| !r.opaque_metadata));
        assert!(rows.iter().any(|r|matches!(&r.change,Some(Change::ContainerDelta { stack:Some(s),.. }) if s.contains("sharpness"))));
        assert!(rows.iter().any(
            |r| matches!(&r.change,Some(Change::Entity { nbt,.. }) if nbt.contains("Color:11b"))
        ));
        let saved: Vec<u8> = db
            .conn
            .query_row("SELECT metadata FROM co_container", [], |r| r.get(0))
            .unwrap();
        assert_eq!(saved, item);
    }
}

#[cfg(test)]
mod rename_tests {
    use super::*;
    #[test]
    fn renamed_user_lookup_follows_uuid_and_preserves_distinct_name_reuse() {
        let mut db = Store::memory().unwrap();
        let entry = |name: &str, uuid: &str, time, change| Entry {
            time,
            actor: Actor {
                name: name.into(),
                uuid: Some(uuid.into()),
            },
            world: "world".into(),
            pos: [0, 64, 0],
            change,
        };
        db.write_batch(&[
            entry(
                "Before",
                "00000000-0000-0000-0000-000000000001",
                1,
                Change::Chat("before rename".into()),
            ),
            entry(
                "After",
                "00000000-0000-0000-0000-000000000001",
                2,
                Change::Chat("after rename".into()),
            ),
            entry(
                "Before",
                "00000000-0000-0000-0000-000000000002",
                3,
                Change::Chat("another person".into()),
            ),
            entry(
                "After",
                "00000000-0000-0000-0000-000000000001",
                4,
                Change::Username {
                    old: "Before".into(),
                    new: "After".into(),
                },
            ),
            entry(
                "After",
                "00000000-0000-0000-0000-000000000001",
                5,
                Change::Username {
                    old: "Before".into(),
                    new: "After".into(),
                },
            ),
        ])
        .unwrap();
        let filter = Filter::parse(
            &["u:After".into(), "a:chat".into(), "r:#global".into()],
            6,
            None,
            None,
            &db.config,
            false,
        )
        .unwrap();
        let rows = db.lookup(&filter, 10, 0).unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|r| r.detail != "another person"));
        assert_eq!(
            db.conn
                .query_row("SELECT COUNT(*) FROM co_username_log", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            1
        );
    }
}

#[cfg(test)]
mod purge_entity_tests {
    use super::*;
    #[test]
    fn purge_preserves_shared_entity_metadata_until_its_final_reference_is_deleted() {
        let mut db = Store::memory().unwrap();
        db.conn.execute_batch("INSERT INTO co_user VALUES(1,0,'Fixture',''); INSERT INTO co_world VALUES(1,'world'); INSERT INTO co_entity_map VALUES(1,'minecraft:sheep'); INSERT INTO co_entity VALUES(77,1,X'010203'); INSERT INTO co_block VALUES(1,1,1,0,64,0,1,77,NULL,NULL,3,0); INSERT INTO co_block VALUES(9,1,1,1,64,0,1,77,NULL,NULL,3,0);").unwrap();
        let mut f = Filter::new(3, None, None);
        f.actions = vec![crate::params::action("kill").unwrap()];
        assert_eq!(db.purge(&f, 100).unwrap(), (1, false));
        assert_eq!(
            db.conn
                .query_row("SELECT COUNT(*) FROM co_entity", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            1
        );
        f.until = 10;
        assert_eq!(db.purge(&f, 100).unwrap(), (1, false));
        assert_eq!(
            db.conn
                .query_row("SELECT COUNT(*) FROM co_entity", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
}

#[cfg(test)]
mod player_inventory_tests {
    use super::*;
    #[test]
    fn inventory_plans_keep_player_identity_and_invert_container_transfers() {
        let mut db = Store::memory().unwrap();
        let uuid = "f3d28cb0-7225-3454-b7c6-3b3ddacb0b8e";
        db.write_batch(&[Entry {
            time: 100,
            actor: Actor {
                name: "Tester".into(),
                uuid: Some(uuid.into()),
            },
            world: "world".into(),
            pos: [0, 70, 0],
            change: Change::Container {
                slot: 0,
                before: Some("{id:\"minecraft:stone\",count:2}".into()),
                after: Some("{id:\"minecraft:diamond\",count:3}".into()),
            },
        }])
        .unwrap();
        let f = crate::params::Filter::parse(
            &["a:inventory", "t:1h", "r:#global"].map(str::to_owned),
            200,
            None,
            None,
            &Config::default(),
            true,
        )
        .unwrap();
        let steps = db.plan(&f, false).unwrap();
        assert_eq!(
            steps.len(),
            2,
            "both halves of a changed-item slot affect the player's inventory"
        );
        assert!(
            steps
                .iter()
                .all(|s| s.record.actor_uuid.as_deref() == Some(uuid))
        );
        assert!(steps.iter().any(|s|matches!(&s.record.change,Some(Change::Item{added:true,amount:2,stack}) if crate::snbt::item(stack)=="minecraft:stone")));
        assert!(steps.iter().any(|s|matches!(&s.record.change,Some(Change::Item{added:false,amount:3,stack}) if crate::snbt::item(stack)=="minecraft:diamond")));
        let step = steps[0].clone();
        assert_eq!(step.rollback_bit, 2);
        let operation = db
            .begin_operation("Tester", "rollback", std::slice::from_ref(&step))
            .unwrap();
        db.complete_step(
            operation,
            0,
            &Applied {
                step: step.clone(),
                before: step.record.change.clone().unwrap(),
                after: Change::PlayerInventory {
                    uuid: uuid.into(),
                    ender: false,
                    before: vec![None; 41],
                    after: vec![None; 41],
                },
            },
        )
        .unwrap();
        let flag: i64 = db
            .conn
            .query_row(
                "SELECT rolled_back FROM co_container WHERE rowid=?1",
                [step.record.rowid],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(flag, 2);
        assert_eq!(
            db.plan(&f, false).unwrap().len(),
            1,
            "inventory flags do not mark a sibling item identity"
        );
        let physical = crate::params::Filter::parse(
            &["a:container", "t:1h", "r:#global"].map(str::to_owned),
            200,
            None,
            None,
            &Config::default(),
            true,
        )
        .unwrap();
        assert_eq!(
            db.plan(&physical, false).unwrap().len(),
            1,
            "inventory rollback does not suppress a physical-container rollback"
        );
    }
    #[test]
    fn legacy_item_metadata_and_quantities_are_reversible_without_rewriting_history() {
        let mut db = Store::memory().unwrap();
        db.conn.execute_batch("INSERT INTO co_user VALUES(1,1,'Tester','f3d28cb0-7225-3454-b7c6-3b3ddacb0b8e');INSERT INTO co_world VALUES(1,'world');INSERT INTO co_material_map VALUES(1,'minecraft:bow');INSERT INTO co_item VALUES(100,1,1,0,70,0,1,NULL,2,2,0);").unwrap();
        let f = crate::params::Filter::parse(
            &["a:item", "t:1h", "r:#global"].map(str::to_owned),
            200,
            None,
            None,
            &Config::default(),
            true,
        )
        .unwrap();
        let steps = db.plan(&f, false).unwrap();
        assert!(matches!(
            &steps[0].record.change,
            Some(Change::Item {
                added: false,
                amount: 2,
                ..
            })
        ));
        let bytes = include_bytes!("../tests/fixtures/item-meta.bin");
        db.conn
            .execute("UPDATE co_item SET data=?1", [bytes.as_slice()])
            .unwrap();
        let steps = db.plan(&f, false).unwrap();
        assert!(!steps[0].record.opaque_metadata);
        assert!(
            matches!(&steps[0].record.change,Some(Change::Item{stack,..}) if stack.contains("minecraft:custom_name"))
        );
        let saved: Vec<u8> = db
            .conn
            .query_row("SELECT data FROM co_item", [], |r| r.get(0))
            .unwrap();
        assert_eq!(saved, bytes);
    }
}

#[cfg(test)]
mod ender_transfer_tests {
    use super::*;
    #[test]
    fn committed_ender_transfers_use_original_actions_and_reversible_player_quantities() {
        let mut db = Store::memory().unwrap();
        let uuid = "f3d28cb0-7225-3454-b7c6-3b3ddacb0b8e";
        let stack = r#"{id:"minecraft:diamond",count:4,components:{"minecraft:custom_name":"Ender fixture"}}"#;
        let entry = |withdrawn| Entry {
            time: 100,
            actor: Actor {
                name: "Tester".into(),
                uuid: Some(uuid.into()),
            },
            world: "world".into(),
            pos: [20, 109, 0],
            change: Change::EnderTransfer {
                withdrawn,
                stack: stack.into(),
                amount: 4,
            },
        };
        db.write_batch(&[entry(false), entry(true)]).unwrap();
        for (filter, action, added) in [("a:-inventory", 5, false), ("a:+inventory", 4, true)] {
            let f = Filter::parse(
                &[filter, "u:Tester", "r:#global", "t:1h"].map(str::to_owned),
                200,
                None,
                None,
                &Config::default(),
                true,
            )
            .unwrap();
            let steps = db.plan(&f, false).unwrap();
            assert_eq!(steps.len(), 1);
            let step = &steps[0];
            assert_eq!(step.record.action, action);
            assert_eq!(step.rollback_bit, 2);
            assert_eq!(step.record.actor_uuid.as_deref(), Some(uuid));
            assert!(
                matches!(&step.record.change,Some(Change::Item{added:a,amount:4,stack:s}) if *a==added && s==stack)
            );
        }
    }
}

#[cfg(test)]
mod reviewed_owner_tests {
    use super::*;
    #[test]
    fn reviewed_owner_mapping_enables_conversion_without_rewriting_history() {
        let mut db = Store::memory().unwrap();
        let blob = include_bytes!("../tests/fixtures/tamed-wolf.bin").to_vec();
        db.conn.execute_batch("INSERT INTO co_user VALUES(1,0,'Fixture',''); INSERT INTO co_world VALUES(1,'world'); INSERT INTO co_entity_map VALUES(1,'minecraft:wolf');").unwrap();
        db.conn
            .execute("INSERT INTO co_entity VALUES(1,42,?1)", [&blob])
            .unwrap();
        db.conn
            .execute_batch("INSERT INTO co_block VALUES(42,1,1,0,64,0,1,1,NULL,NULL,3,0)")
            .unwrap();
        let mut f = Filter::new(43, Some("world"), None);
        f.actions = vec![crate::params::action("kill").unwrap()];
        let refused = db.lookup(&f, 10, 0).unwrap();
        assert!(refused[0].opaque_metadata);
        assert!(refused[0].change.is_none());
        let config = Config::parse(
            "horizon-owner-uuids: {FixtureOwner: '00000001-0000-0002-0000-000300000004'}",
        )
        .unwrap();
        db.config = config;
        let converted = db.lookup(&f, 10, 0).unwrap();
        assert!(!converted[0].opaque_metadata);
        let Some(Change::Entity { nbt, .. }) = &converted[0].change else {
            panic!("missing converted entity")
        };
        assert_eq!(crate::snbt::fields(nbt)["Owner"], "[I;1,2,3,4]");
        assert_eq!(crate::snbt::fields(nbt)["variant"], "\"minecraft:rusty\"");
        assert_eq!(
            db.conn
                .query_row("SELECT metadata FROM co_entity WHERE id=1", [], |r| r
                    .get::<_, Vec<u8>>(0))
                .unwrap(),
            blob
        );
        db.config = Config::parse(
            "horizon-owner-uuids: {DifferentOwner: '00000001-0000-0002-0000-000300000004'}",
        )
        .unwrap();
        assert!(db.lookup(&f, 10, 0).unwrap()[0].opaque_metadata);
        assert!(Config::parse("horizon-owner-uuids: {FixtureOwner: invalid}").is_err());
        assert!(
            Config::parse(
                "horizon-owner-uuids: {FixtureOwner: '00000000-0000-0000-0000-000000000000'}"
            )
            .is_err()
        );
    }
}
