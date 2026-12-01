//! SQLite storage for memories, projects, artifacts and usage (ADR 0001 section 9, ADR 0003).
//!
//! One database file in the app data directory. Access rules stay in [`UserScope`] and
//! [`crate::project::ProjectService`]; this module only stores rows.
//!
//! Every write to a synced table also records a [`Change`] (ADR 0004). Changes made here
//! wait in the outbox until they are pushed; changes from other devices come in through
//! [`SqliteStore::apply`], where the newest stamp per record wins and deletes stay deleted.

use crate::artifact::{Artifact, ArtifactId, ArtifactStore};
use crate::identity::UserId;
use crate::memory::{rank, Memory, MemoryError, MemoryStore, Origin, Scope, UserScope};
use crate::project::{Project, ProjectId, ProjectStore};
use crate::sync::{self, table, Change, Clock, Op, Stamp};
use crate::thread::{Decision, Thread, ThreadId, ThreadMessage, ThreadStore};
use crate::usage::{PlanLimits, Usage, UsageFilter, UsageRecord, UsageStore};
use clanky_core::chat::{SavedChat, SavedMessage};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS memories (
    id         INTEGER PRIMARY KEY,
    scope      TEXT    NOT NULL,          -- private | household | project
    project_id INTEGER,                   -- set for project memories
    owner      TEXT    NOT NULL,
    text       TEXT    NOT NULL,
    created    INTEGER NOT NULL,          -- unix seconds
    origin     TEXT    NOT NULL DEFAULT 'clanky'
);
CREATE INDEX IF NOT EXISTS memories_project ON memories(project_id);
CREATE TABLE IF NOT EXISTS projects (
    id   INTEGER PRIMARY KEY,
    data TEXT NOT NULL                    -- Project as JSON
);
CREATE TABLE IF NOT EXISTS artifacts (
    id         INTEGER PRIMARY KEY,
    project_id INTEGER,
    data       TEXT NOT NULL              -- Artifact as JSON
);
CREATE TABLE IF NOT EXISTS usage (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    at          INTEGER NOT NULL,          -- unix seconds
    provider    TEXT    NOT NULL,
    model       TEXT,
    user        TEXT    NOT NULL,
    project_id  INTEGER,
    thread_id   INTEGER,
    conversation TEXT   NOT NULL,
    duration_ms INTEGER NOT NULL,
    input_tokens  INTEGER NOT NULL,
    output_tokens INTEGER NOT NULL,
    cache_read_tokens  INTEGER NOT NULL,
    cache_write_tokens INTEGER NOT NULL,
    cost_usd    REAL
);
CREATE INDEX IF NOT EXISTS usage_at ON usage(at);
CREATE TABLE IF NOT EXISTS usage_limits (
    provider TEXT PRIMARY KEY,
    data     TEXT NOT NULL                -- PlanLimits as JSON
);
CREATE TABLE IF NOT EXISTS artifact_versions (
    artifact_id INTEGER NOT NULL REFERENCES artifacts(id) ON DELETE CASCADE,
    version     INTEGER NOT NULL,
    content     TEXT    NOT NULL,
    created     INTEGER NOT NULL,
    PRIMARY KEY (artifact_id, version)
);
CREATE TABLE IF NOT EXISTS meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
-- Every change to a synced table, in the order it happened here (ADR 0004).
CREATE TABLE IF NOT EXISTS changes (
    seq     INTEGER PRIMARY KEY AUTOINCREMENT,
    tbl     TEXT    NOT NULL,
    record  INTEGER NOT NULL,
    op      TEXT    NOT NULL,             -- put | delete
    payload TEXT    NOT NULL,             -- JSON
    stamp   TEXT    NOT NULL,             -- hybrid logical clock, sorts as text
    local   INTEGER NOT NULL,             -- 1 when made on this device
    pushed  INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS changes_outbox ON changes(local, pushed);
CREATE TABLE IF NOT EXISTS threads (
    id         INTEGER PRIMARY KEY,
    project_id INTEGER NOT NULL,
    data       TEXT    NOT NULL           -- Thread as JSON
);
CREATE TABLE IF NOT EXISTS thread_messages (
    seq       INTEGER PRIMARY KEY AUTOINCREMENT,
    id        INTEGER NOT NULL UNIQUE,
    thread_id INTEGER NOT NULL,
    data      TEXT    NOT NULL            -- ThreadMessage as JSON
);
CREATE TABLE IF NOT EXISTS decisions (
    id        INTEGER PRIMARY KEY,
    thread_id INTEGER NOT NULL,
    data      TEXT    NOT NULL            -- Decision as JSON
);
CREATE TABLE IF NOT EXISTS chat_lines (
    seq        INTEGER PRIMARY KEY AUTOINCREMENT,
    id         INTEGER NOT NULL UNIQUE,
    project_id INTEGER NOT NULL,
    data       TEXT    NOT NULL           -- project chat line as JSON
);
-- Conversations from the chat bubble (the chat history).
CREATE TABLE IF NOT EXISTS chats (
    id    INTEGER PRIMARY KEY,
    owner TEXT    NOT NULL,
    data  TEXT    NOT NULL                -- title, started, updated as JSON
);
CREATE TABLE IF NOT EXISTS chat_messages (
    seq     INTEGER PRIMARY KEY AUTOINCREMENT,
    id      INTEGER NOT NULL UNIQUE,
    chat_id INTEGER NOT NULL,
    idx     INTEGER NOT NULL,             -- position in the conversation
    data    TEXT    NOT NULL              -- author and text as JSON
);
CREATE INDEX IF NOT EXISTS chat_messages_chat ON chat_messages(chat_id, idx);
CREATE TABLE IF NOT EXISTS shared_settings (
    id        INTEGER PRIMARY KEY,         -- sync::setting_record(namespace, key)
    namespace TEXT NOT NULL,
    key       TEXT NOT NULL,
    value     TEXT NOT NULL                -- JSON
);
-- The newest stamp each record has seen, and whether that was a delete.
CREATE TABLE IF NOT EXISTS stamps (
    tbl     TEXT    NOT NULL,
    record  INTEGER NOT NULL,
    stamp   TEXT    NOT NULL,
    deleted INTEGER NOT NULL,
    PRIMARY KEY (tbl, record)
);
";

/// Largest integer a JavaScript number holds exactly.
const MAX_SAFE_ID: u64 = (1 << 53) - 1;

/// Integer columns that hold ids.
const ID_COLUMNS: &[(&str, &str)] = &[
    ("memories", "id"),
    ("memories", "project_id"),
    ("projects", "id"),
    ("artifacts", "id"),
    ("artifacts", "project_id"),
    ("artifact_versions", "artifact_id"),
    ("threads", "id"),
    ("threads", "project_id"),
    ("thread_messages", "id"),
    ("thread_messages", "thread_id"),
    ("decisions", "id"),
    ("decisions", "thread_id"),
    ("chat_lines", "id"),
    ("chat_lines", "project_id"),
    ("chats", "id"),
    ("chat_messages", "id"),
    ("chat_messages", "chat_id"),
    ("changes", "record"),
    ("stamps", "record"),
];

/// JSON columns, keyed by a row's rowid.
const JSON_COLUMNS: &[(&str, &str)] = &[
    ("projects", "data"),
    ("artifacts", "data"),
    ("threads", "data"),
    ("thread_messages", "data"),
    ("decisions", "data"),
    ("chat_lines", "data"),
    ("changes", "payload"),
];

/// Builds from before ids were capped at 53 bits made 63-bit ids, which a JavaScript
/// number can't hold: the desktop windows then asked for an id that doesn't exist.
/// Shifts every such id right by 11 bits, the same way `sync::new_id` caps them, so
/// each one maps to the same new id in every table and in every JSON payload. Runs
/// once per database.
fn shrink_ids(db: &Connection) -> Result<(), StoreError> {
    let done: Option<String> = db
        .query_row("SELECT value FROM meta WHERE key = 'ids_53'", [], |r| {
            r.get(0)
        })
        .optional()?;
    if done.is_some() {
        return Ok(());
    }
    let tx = db.unchecked_transaction()?;
    for (table, column) in ID_COLUMNS {
        tx.execute(
            &format!("UPDATE {table} SET {column} = {column} >> 11 WHERE {column} > ?1"),
            params![MAX_SAFE_ID as i64],
        )?;
    }
    for (table, column) in JSON_COLUMNS {
        let rows: Vec<(i64, String)> = {
            let mut stmt = tx.prepare(&format!("SELECT rowid, {column} FROM {table}"))?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.filter_map(Result::ok).collect()
        };
        for (rowid, text) in rows {
            let Ok(mut value) = serde_json::from_str::<Value>(&text) else {
                continue;
            };
            if shrink_json(&mut value) {
                tx.execute(
                    &format!("UPDATE {table} SET {column} = ?1 WHERE rowid = ?2"),
                    params![value.to_string(), rowid],
                )?;
            }
        }
    }
    tx.execute("INSERT INTO meta (key, value) VALUES ('ids_53', '1')", [])?;
    tx.commit()?;
    Ok(())
}

/// Shifts every number above [`MAX_SAFE_ID`]; true when something changed.
fn shrink_json(value: &mut Value) -> bool {
    match value {
        Value::Number(n) => match n.as_u64() {
            Some(id) if id > MAX_SAFE_ID => {
                *value = Value::from(id >> 11);
                true
            }
            _ => false,
        },
        Value::Array(items) => items.iter_mut().fold(false, |c, v| shrink_json(v) | c),
        Value::Object(map) => map.values_mut().fold(false, |c, v| shrink_json(v) | c),
        _ => false,
    }
}

pub struct SqliteStore {
    db: Mutex<Connection>,
    clock: Clock,
}

#[derive(Debug)]
pub struct StoreError(pub String);

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for StoreError {}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        Self(e.to_string())
    }
}

/// A change waiting to be pushed, or one handed out to other devices, with its local
/// sequence number.
#[derive(Clone, Debug, PartialEq)]
pub struct Logged {
    pub seq: i64,
    pub change: Change,
}

impl SqliteStore {
    /// Opens (or creates) the database at `path`, creating parent folders.
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| StoreError(e.to_string()))?;
        }
        Self::init(Connection::open(path)?)
    }

    /// A private database that lives only as long as this value; for tests.
    pub fn in_memory() -> Result<Self, StoreError> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(db: Connection) -> Result<Self, StoreError> {
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.execute_batch(SCHEMA)?;
        // Before foreign keys are on: it rewrites keys that rows refer to.
        shrink_ids(&db)?;
        db.pragma_update(None, "foreign_keys", "ON")?;
        // Databases from before memories had an origin.
        let _ = db.execute(
            "ALTER TABLE memories ADD COLUMN origin TEXT NOT NULL DEFAULT 'clanky'",
            [],
        );
        let device = match db
            .query_row("SELECT value FROM meta WHERE key = 'device'", [], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
        {
            Some(d) => d,
            None => {
                let d = sync::new_device_id();
                db.execute(
                    "INSERT INTO meta (key, value) VALUES ('device', ?1)",
                    params![d],
                )?;
                d
            }
        };
        let clock = Clock::new(device);
        let newest: Option<String> = db
            .query_row("SELECT MAX(stamp) FROM changes", [], |r| r.get(0))
            .optional()?
            .flatten();
        if let Some(stamp) = newest.as_deref().and_then(Stamp::parse) {
            clock.observe(&stamp);
        }
        Ok(Self {
            db: Mutex::new(db),
            clock,
        })
    }

    /// This device's id in sync.
    pub fn device(&self) -> &str {
        self.clock.device()
    }

    /// A value in the store's own key/value table, e.g. the last hub sequence seen.
    pub fn meta(&self, key: &str) -> Option<String> {
        let db = self.db.lock().unwrap();
        db.query_row("SELECT value FROM meta WHERE key = ?1", params![key], |r| {
            r.get(0)
        })
        .optional()
        .ok()
        .flatten()
    }

    pub fn set_meta(&self, key: &str, value: &str) {
        let db = self.db.lock().unwrap();
        let _ = db.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2) \
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![key, value],
        );
    }

    /// Records a change to a shared setting made on this device.
    pub fn record_setting(&self, namespace: &str, key: &str, value: &Value) {
        let id = sync::setting_record(namespace, key);
        let db = self.db.lock().unwrap();
        let _ = db.execute(
            "INSERT INTO shared_settings (id, namespace, key, value) VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT (id) DO UPDATE SET value = excluded.value",
            params![id as i64, namespace, key, value.to_string()],
        );
        let payload = json!({ "namespace": namespace, "key": key, "value": value });
        self.record(&db, table::SETTINGS, id, Op::Put, payload);
    }

    /// Every shared setting stored here: `(namespace, key, value)`.
    pub fn shared_settings(&self) -> Vec<(String, String, Value)> {
        let db = self.db.lock().unwrap();
        let Ok(mut stmt) = db.prepare("SELECT namespace, key, value FROM shared_settings") else {
            return Vec::new();
        };
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        });
        let Ok(rows) = rows else { return Vec::new() };
        rows.filter_map(Result::ok)
            .filter_map(|(ns, key, v)| Some((ns, key, serde_json::from_str(&v).ok()?)))
            .collect()
    }

    /// The newest put payload recorded for a record, here or applied from elsewhere.
    pub fn last_payload(&self, tbl: &str, record: u64) -> Option<Value> {
        let db = self.db.lock().unwrap();
        let text: String = db
            .query_row(
                "SELECT payload FROM changes WHERE tbl = ?1 AND record = ?2 AND op = 'put' \
                 ORDER BY seq DESC LIMIT 1",
                params![tbl, record as i64],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten()?;
        serde_json::from_str(&text).ok()
    }

    /// The newest local sequence number, 0 when nothing changed yet.
    pub fn last_seq(&self) -> i64 {
        let db = self.db.lock().unwrap();
        db.query_row("SELECT COALESCE(MAX(seq), 0) FROM changes", [], |r| {
            r.get(0)
        })
        .unwrap_or(0)
    }

    /// The project a stored record belongs to, for the hub's rights check. `None` when
    /// the record has no project (or is not here).
    pub fn project_of(&self, tbl: &str, record: u64) -> Option<ProjectId> {
        let db = self.db.lock().unwrap();
        let sql = match tbl {
            table::MEMORIES => "SELECT project_id FROM memories WHERE id = ?1",
            table::PROJECTS => "SELECT id FROM projects WHERE id = ?1",
            table::ARTIFACTS | table::ARTIFACT_VERSIONS => {
                "SELECT project_id FROM artifacts WHERE id = ?1"
            }
            table::THREADS => "SELECT project_id FROM threads WHERE id = ?1",
            table::THREAD_MESSAGES => {
                "SELECT t.project_id FROM thread_messages m JOIN threads t ON t.id = m.thread_id WHERE m.id = ?1"
            }
            table::DECISIONS => {
                // Clanky's own questions belong to no thread.
                "SELECT json_extract(data, '$.project') FROM decisions WHERE id = ?1"
            }
            table::CHAT_LINES => "SELECT project_id FROM chat_lines WHERE id = ?1",
            _ => return None,
        };
        db.query_row(sql, params![record as i64], |r| r.get::<_, Option<i64>>(0))
            .optional()
            .ok()
            .flatten()
            .flatten()
            .map(|p| ProjectId(p as u64))
    }

    /// Records a change made on this device.
    fn record(&self, db: &Connection, tbl: &str, record: u64, op: Op, payload: Value) {
        let stamp = self.clock.tick();
        let _ = db.execute(
            "INSERT INTO changes (tbl, record, op, payload, stamp, local) \
             VALUES (?1, ?2, ?3, ?4, ?5, 1)",
            params![
                tbl,
                record as i64,
                op.as_str(),
                payload.to_string(),
                stamp.to_string()
            ],
        );
        Self::set_stamp(db, tbl, record, &stamp, op);
    }

    fn set_stamp(db: &Connection, tbl: &str, record: u64, stamp: &Stamp, op: Op) {
        if table::append_only(tbl) {
            return; // added only, never conflicts
        }
        let _ = db.execute(
            "INSERT INTO stamps (tbl, record, stamp, deleted) VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT (tbl, record) DO UPDATE SET stamp = excluded.stamp, deleted = excluded.deleted",
            params![tbl, record as i64, stamp.to_string(), op == Op::Delete],
        );
    }

    fn read_changes(db: &Connection, sql: &str, arg: i64) -> Vec<Logged> {
        let Ok(mut stmt) = db.prepare(sql) else {
            return Vec::new();
        };
        let rows = stmt.query_map(params![arg], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
            ))
        });
        let Ok(rows) = rows else { return Vec::new() };
        rows.filter_map(Result::ok)
            .filter_map(|(seq, tbl, record, op, payload, stamp)| {
                Some(Logged {
                    seq,
                    change: Change {
                        table: tbl,
                        record: record as u64,
                        op: Op::parse(&op)?,
                        payload: serde_json::from_str(&payload).ok()?,
                        stamp: Stamp::parse(&stamp)?,
                    },
                })
            })
            .collect()
    }

    /// Changes made on this device that were not pushed yet, oldest first.
    pub fn outbox(&self) -> Vec<Logged> {
        let db = self.db.lock().unwrap();
        Self::read_changes(
            &db,
            "SELECT seq, tbl, record, op, payload, stamp FROM changes \
             WHERE local = 1 AND pushed = 0 AND seq > ?1 ORDER BY seq",
            0,
        )
    }

    /// Marks the outbox as pushed up to and including `seq`.
    pub fn mark_pushed(&self, seq: i64) {
        let db = self.db.lock().unwrap();
        let _ = db.execute(
            "UPDATE changes SET pushed = 1 WHERE local = 1 AND seq <= ?1",
            params![seq],
        );
    }

    /// Every change stored here after `seq`, from this device and others; what a hub
    /// sends to a device that has seen up to `seq`.
    pub fn changes_after(&self, seq: i64) -> Vec<Logged> {
        let db = self.db.lock().unwrap();
        Self::read_changes(
            &db,
            "SELECT seq, tbl, record, op, payload, stamp FROM changes WHERE seq > ?1 ORDER BY seq",
            seq,
        )
    }

    /// Applies a change from another device. Returns false when a newer change to the
    /// same record is already here, or the change can't be read.
    pub fn apply(&self, change: &Change) -> Result<bool, StoreError> {
        self.clock.observe(&change.stamp);
        let db = self.db.lock().unwrap();
        let known: Option<String> = db
            .query_row(
                "SELECT stamp FROM stamps WHERE tbl = ?1 AND record = ?2",
                params![change.table, change.record as i64],
                |r| r.get(0),
            )
            .optional()?;
        if known
            .as_deref()
            .and_then(Stamp::parse)
            .is_some_and(|k| k >= change.stamp)
        {
            return Ok(false);
        }
        let applied = Self::write(&db, change)?;
        if applied {
            db.execute(
                "INSERT INTO changes (tbl, record, op, payload, stamp, local) \
                 VALUES (?1, ?2, ?3, ?4, ?5, 0)",
                params![
                    change.table,
                    change.record as i64,
                    change.op.as_str(),
                    change.payload.to_string(),
                    change.stamp.to_string()
                ],
            )?;
            Self::set_stamp(&db, &change.table, change.record, &change.stamp, change.op);
        }
        Ok(applied)
    }

    /// Writes a remote change to its table, without recording a new change.
    fn write(db: &Connection, c: &Change) -> Result<bool, StoreError> {
        let id = c.record as i64;
        let p = &c.payload;
        match (c.table.as_str(), c.op) {
            (table::MEMORIES, Op::Put) => {
                let scope = p["scope"].as_str().unwrap_or_default();
                if !matches!(scope, "private" | "household" | "project") {
                    return Ok(false);
                }
                db.execute(
                    "INSERT INTO memories (id, scope, project_id, owner, text, created, origin) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) ON CONFLICT (id) DO UPDATE SET \
                     scope = excluded.scope, project_id = excluded.project_id, owner = excluded.owner, \
                     text = excluded.text, created = excluded.created, origin = excluded.origin",
                    params![
                        id,
                        scope,
                        p["project_id"].as_i64(),
                        p["owner"].as_str().unwrap_or_default(),
                        p["text"].as_str().unwrap_or_default(),
                        p["created"].as_i64().unwrap_or_default(),
                        p["origin"].as_str().unwrap_or("clanky"),
                    ],
                )?;
            }
            (table::MEMORIES, Op::Delete) => {
                db.execute("DELETE FROM memories WHERE id = ?1", params![id])?;
            }
            (table::PROJECTS, Op::Put) => {
                let project: Project = match serde_json::from_value(p.clone()) {
                    Ok(project) => project,
                    Err(_) => return Ok(false),
                };
                db.execute(
                    "INSERT INTO projects (id, data) VALUES (?1, ?2) \
                     ON CONFLICT (id) DO UPDATE SET data = excluded.data",
                    params![id, to_json(&project)],
                )?;
            }
            (table::PROJECTS, Op::Delete) => {
                db.execute("DELETE FROM projects WHERE id = ?1", params![id])?;
                // The chat is append-only and has no deletes of its own.
                db.execute("DELETE FROM chat_lines WHERE project_id = ?1", params![id])?;
            }
            (table::ARTIFACTS, Op::Put) => {
                let mut artifact: Artifact = match serde_json::from_value(p.clone()) {
                    Ok(a) => a,
                    Err(_) => return Ok(false),
                };
                // The version count follows the versions that are actually here.
                artifact.versions = Self::max_version(db, artifact.id);
                db.execute(
                    "INSERT INTO artifacts (id, project_id, data) VALUES (?1, ?2, ?3) \
                     ON CONFLICT (id) DO UPDATE SET project_id = excluded.project_id, data = excluded.data",
                    params![
                        id,
                        artifact.project.map(|p| p.0 as i64),
                        serde_json::to_string(&artifact).unwrap_or_default()
                    ],
                )?;
            }
            (table::ARTIFACTS, Op::Delete) => {
                db.execute("DELETE FROM artifacts WHERE id = ?1", params![id])?;
            }
            (table::ARTIFACT_VERSIONS, Op::Put) => {
                let Some(mut artifact) = Self::artifact_in(db, ArtifactId(c.record)) else {
                    return Ok(false); // the artifact was deleted here
                };
                let content = p["content"].as_str().unwrap_or_default();
                let wanted = p["version"].as_u64().unwrap_or(0) as u32;
                let existing: Option<String> = db
                    .query_row(
                        "SELECT content FROM artifact_versions WHERE artifact_id = ?1 AND version = ?2",
                        params![id, wanted],
                        |r| r.get(0),
                    )
                    .optional()?;
                // Two devices made the same version number: keep both, this one after.
                let version = match existing {
                    Some(same) if same == content => return Ok(true),
                    Some(_) => Self::max_version(db, artifact.id) + 1,
                    None => wanted,
                };
                db.execute(
                    "INSERT INTO artifact_versions (artifact_id, version, content, created) \
                     VALUES (?1, ?2, ?3, ?4)",
                    params![
                        id,
                        version,
                        content,
                        p["created"].as_i64().unwrap_or_default()
                    ],
                )?;
                artifact.versions = Self::max_version(db, artifact.id);
                Self::save_artifact(db, &artifact);
            }
            (table::THREADS, Op::Put) => {
                let Some(project) = p["project"].as_i64() else {
                    return Ok(false);
                };
                db.execute(
                    "INSERT INTO threads (id, project_id, data) VALUES (?1, ?2, ?3) \
                     ON CONFLICT (id) DO UPDATE SET project_id = excluded.project_id, data = excluded.data",
                    params![id, project, p.to_string()],
                )?;
            }
            (table::DECISIONS, Op::Put) => {
                db.execute(
                    "INSERT INTO decisions (id, thread_id, data) VALUES (?1, ?2, ?3) \
                     ON CONFLICT (id) DO UPDATE SET thread_id = excluded.thread_id, data = excluded.data",
                    params![id, p["thread"].as_i64().unwrap_or_default(), p.to_string()],
                )?;
            }
            (table::THREAD_MESSAGES, Op::Put) => {
                db.execute(
                    "INSERT OR IGNORE INTO thread_messages (id, thread_id, data) VALUES (?1, ?2, ?3)",
                    params![id, p["thread"].as_i64().unwrap_or_default(), p.to_string()],
                )?;
            }
            (table::CHAT_LINES, Op::Put) => {
                db.execute(
                    "INSERT OR IGNORE INTO chat_lines (id, project_id, data) VALUES (?1, ?2, ?3)",
                    params![id, p["project"].as_i64().unwrap_or_default(), p.to_string()],
                )?;
            }
            (table::SETTINGS, Op::Put) => {
                let (Some(ns), Some(key)) = (p["namespace"].as_str(), p["key"].as_str()) else {
                    return Ok(false);
                };
                db.execute(
                    "INSERT INTO shared_settings (id, namespace, key, value) VALUES (?1, ?2, ?3, ?4) \
                     ON CONFLICT (id) DO UPDATE SET value = excluded.value",
                    params![id, ns, key, p["value"].to_string()],
                )?;
            }
            (table::CHATS, Op::Put) => {
                let Some(owner) = p["owner"].as_str() else {
                    return Ok(false);
                };
                db.execute(
                    "INSERT INTO chats (id, owner, data) VALUES (?1, ?2, ?3) \
                     ON CONFLICT (id) DO UPDATE SET owner = excluded.owner, data = excluded.data",
                    params![id, owner, p.to_string()],
                )?;
            }
            (table::CHATS, Op::Delete) => {
                db.execute("DELETE FROM chats WHERE id = ?1", params![id])?;
                // Messages are append-only and go with their chat.
                db.execute("DELETE FROM chat_messages WHERE chat_id = ?1", params![id])?;
            }
            (table::CHAT_MESSAGES, Op::Put) => {
                let (Some(chat), Some(idx)) = (p["chat"].as_i64(), p["index"].as_i64()) else {
                    return Ok(false);
                };
                db.execute(
                    "INSERT OR IGNORE INTO chat_messages (id, chat_id, idx, data) VALUES (?1, ?2, ?3, ?4)",
                    params![id, chat, idx, p.to_string()],
                )?;
            }
            (table::THREADS, Op::Delete) => {
                db.execute("DELETE FROM threads WHERE id = ?1", params![id])?;
                // Messages are append-only and go with their thread.
                db.execute(
                    "DELETE FROM thread_messages WHERE thread_id = ?1",
                    params![id],
                )?;
            }
            (table::DECISIONS, Op::Delete) => {
                db.execute("DELETE FROM decisions WHERE id = ?1", params![id])?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn max_version(db: &Connection, id: ArtifactId) -> u32 {
        db.query_row(
            "SELECT COALESCE(MAX(version), 0) FROM artifact_versions WHERE artifact_id = ?1",
            params![id.0 as i64],
            |r| r.get(0),
        )
        .unwrap_or(0)
    }

    fn memories(&self) -> Vec<Memory> {
        let db = self.db.lock().unwrap();
        let Ok(mut stmt) =
            db.prepare("SELECT id, scope, project_id, owner, text, created, origin FROM memories")
        else {
            return Vec::new();
        };
        let rows = stmt.query_map([], |r| {
            let scope: String = r.get(1)?;
            let project: Option<i64> = r.get(2)?;
            Ok((
                r.get::<_, i64>(0)?,
                scope,
                project,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, i64>(5)?,
                r.get::<_, String>(6)?,
            ))
        });
        let Ok(rows) = rows else { return Vec::new() };
        rows.filter_map(Result::ok)
            .filter_map(|(id, scope, project, owner, text, created, origin)| {
                let scope = match (scope.as_str(), project) {
                    ("private", _) => Scope::Private,
                    ("household", _) => Scope::Household,
                    ("project", Some(p)) => Scope::Project(ProjectId(p as u64)),
                    _ => return None,
                };
                Some(Memory {
                    id: id as u64,
                    scope,
                    owner: UserId::new(owner),
                    text,
                    created: UNIX_EPOCH + Duration::from_secs(created.max(0) as u64),
                    origin: Origin::parse(&origin),
                })
            })
            .collect()
    }
}

fn scope_columns(scope: Scope) -> (&'static str, Option<i64>) {
    match scope {
        Scope::Private => ("private", None),
        Scope::Household => ("household", None),
        Scope::Project(id) => ("project", Some(id.0 as i64)),
    }
}

fn err(e: rusqlite::Error) -> MemoryError {
    MemoryError(e.to_string())
}

impl MemoryStore for SqliteStore {
    fn remember_from(
        &self,
        who: &UserScope,
        scope: Scope,
        text: &str,
        origin: Origin,
    ) -> Result<Memory, MemoryError> {
        if !who.can_write(scope) {
            return Err(MemoryError(format!(
                "not allowed to write {scope:?} memory"
            )));
        }
        let text = text.trim();
        if text.is_empty() {
            return Err(MemoryError("memory text is empty".into()));
        }
        let created = SystemTime::now();
        let secs = created
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        let memory = Memory {
            id: sync::new_id(),
            scope,
            owner: who.user().clone(),
            text: text.to_string(),
            created: UNIX_EPOCH + Duration::from_secs(secs as u64),
            origin,
        };
        let (kind, project) = scope_columns(scope);
        let db = self.db.lock().unwrap();
        db.execute(
            "INSERT INTO memories (id, scope, project_id, owner, text, created, origin) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                memory.id as i64,
                kind,
                project,
                who.user().as_str(),
                text,
                secs,
                origin.as_str()
            ],
        )
        .map_err(err)?;
        self.record(
            &db,
            table::MEMORIES,
            memory.id,
            Op::Put,
            memory_payload(&memory),
        );
        Ok(memory)
    }

    fn list(&self, who: &UserScope, scope: Scope) -> Vec<Memory> {
        let mut list: Vec<Memory> = self
            .memories()
            .into_iter()
            .filter(|m| m.scope == scope && who.can_read(m))
            .collect();
        list.sort_by_key(|m| std::cmp::Reverse(m.id));
        list
    }

    fn edit(&self, who: &UserScope, id: u64, text: &str) -> Result<Memory, MemoryError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(MemoryError("memory text is empty".into()));
        }
        let mut memory = self
            .memories()
            .into_iter()
            .find(|m| m.id == id && who.can_read(m))
            .ok_or_else(|| MemoryError("memory not found".into()))?;
        if !who.can_write(memory.scope) {
            return Err(MemoryError("not allowed to change this memory".into()));
        }
        let db = self.db.lock().unwrap();
        db.execute(
            "UPDATE memories SET text = ?1, origin = 'person' WHERE id = ?2",
            params![text, id as i64],
        )
        .map_err(err)?;
        memory.text = text.to_string();
        memory.origin = Origin::Person;
        self.record(
            &db,
            table::MEMORIES,
            memory.id,
            Op::Put,
            memory_payload(&memory),
        );
        Ok(memory)
    }

    fn recall(&self, who: &UserScope, query: &str, limit: usize) -> Vec<Memory> {
        rank(self.memories().iter(), who, query, limit)
    }

    fn forget(&self, who: &UserScope, id: u64) -> Result<bool, MemoryError> {
        let Some(memory) = self
            .memories()
            .into_iter()
            .find(|m| m.id == id && who.can_read(m))
        else {
            return Ok(false);
        };
        if !who.can_write(memory.scope) {
            return Err(MemoryError("not allowed to delete this memory".into()));
        }
        let db = self.db.lock().unwrap();
        let n = db
            .execute("DELETE FROM memories WHERE id = ?1", params![id as i64])
            .map_err(err)?;
        if n > 0 {
            self.record(&db, table::MEMORIES, id, Op::Delete, Value::Null);
        }
        Ok(n > 0)
    }

    fn purge_user(&self, user: &UserId) -> usize {
        let db = self.db.lock().unwrap();
        self.delete_where(
            &db,
            table::MEMORIES,
            "memories WHERE scope = 'private' AND owner = ?1",
            &user.as_str(),
        )
    }

    fn purge_project(&self, project: ProjectId) -> usize {
        let db = self.db.lock().unwrap();
        self.delete_where(
            &db,
            table::MEMORIES,
            "memories WHERE scope = 'project' AND project_id = ?1",
            &(project.0 as i64),
        )
    }
}

fn memory_payload(m: &Memory) -> Value {
    let (scope, project) = scope_columns(m.scope);
    json!({
        "scope": scope,
        "project_id": project,
        "owner": m.owner.as_str(),
        "text": m.text,
        "created": m.created.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs(),
        "origin": m.origin.as_str(),
    })
}

impl SqliteStore {
    /// Deletes the rows `from` selects (a `<table> WHERE ...` clause with one parameter)
    /// one by one, recording a delete for each.
    fn delete_where(
        &self,
        db: &Connection,
        tbl: &str,
        from: &str,
        arg: &dyn rusqlite::ToSql,
    ) -> usize {
        let ids: Vec<i64> = db
            .prepare(&format!("SELECT id FROM {from}"))
            .and_then(|mut stmt| {
                stmt.query_map([arg], |r| r.get(0))
                    .map(|rows| rows.filter_map(Result::ok).collect())
            })
            .unwrap_or_default();
        let mut n = 0;
        for id in ids {
            if db
                .execute(&format!("DELETE FROM {tbl} WHERE id = ?1"), params![id])
                .unwrap_or(0)
                > 0
            {
                self.record(db, tbl, id as u64, Op::Delete, Value::Null);
                n += 1;
            }
        }
        n
    }
}

fn to_json(p: &Project) -> String {
    serde_json::to_string(p).unwrap_or_default()
}

impl ProjectStore for SqliteStore {
    fn insert(&self, mut project: Project) -> Project {
        let db = self.db.lock().unwrap();
        project.id = ProjectId(sync::new_id());
        if db
            .execute(
                "INSERT INTO projects (id, data) VALUES (?1, ?2)",
                params![project.id.0 as i64, to_json(&project)],
            )
            .is_ok()
        {
            self.record(&db, table::PROJECTS, project.id.0, Op::Put, json!(project));
        }
        project
    }

    fn get(&self, id: ProjectId) -> Option<Project> {
        let db = self.db.lock().unwrap();
        let data: Option<String> = db
            .query_row(
                "SELECT data FROM projects WHERE id = ?1",
                params![id.0 as i64],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten();
        data.and_then(|d| serde_json::from_str(&d).ok())
    }

    fn all(&self) -> Vec<Project> {
        let db = self.db.lock().unwrap();
        let Ok(mut stmt) = db.prepare("SELECT data FROM projects ORDER BY id") else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) else {
            return Vec::new();
        };
        rows.filter_map(Result::ok)
            .filter_map(|d| serde_json::from_str(&d).ok())
            .collect()
    }

    fn put(&self, project: Project) {
        let db = self.db.lock().unwrap();
        if db
            .execute(
                "UPDATE projects SET data = ?1 WHERE id = ?2",
                params![to_json(&project), project.id.0 as i64],
            )
            .unwrap_or(0)
            > 0
        {
            self.record(&db, table::PROJECTS, project.id.0, Op::Put, json!(project));
        }
    }

    fn remove(&self, id: ProjectId) -> bool {
        let db = self.db.lock().unwrap();
        let removed = db
            .execute("DELETE FROM projects WHERE id = ?1", params![id.0 as i64])
            .map(|n| n > 0)
            .unwrap_or(false);
        if removed {
            self.record(&db, table::PROJECTS, id.0, Op::Delete, Value::Null);
        }
        removed
    }
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

impl SqliteStore {
    /// Saves an artifact and records the change.
    fn put_artifact(&self, db: &Connection, a: &Artifact) {
        Self::save_artifact(db, a);
        self.record(db, table::ARTIFACTS, a.id.0, Op::Put, json!(a));
    }

    fn record_version(
        &self,
        db: &Connection,
        id: ArtifactId,
        version: u32,
        content: &str,
        created: i64,
    ) {
        self.record(
            db,
            table::ARTIFACT_VERSIONS,
            id.0,
            Op::Put,
            json!({ "version": version, "content": content, "created": created }),
        );
    }

    fn save_artifact(db: &Connection, a: &Artifact) {
        let _ = db.execute(
            "UPDATE artifacts SET data = ?1 WHERE id = ?2",
            params![serde_json::to_string(a).unwrap_or_default(), a.id.0 as i64],
        );
    }

    fn artifact_in(db: &Connection, id: ArtifactId) -> Option<Artifact> {
        let data: String = db
            .query_row(
                "SELECT data FROM artifacts WHERE id = ?1",
                params![id.0 as i64],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten()?;
        serde_json::from_str(&data).ok()
    }
}

impl ArtifactStore for SqliteStore {
    fn create(&self, mut artifact: Artifact, content: &str) -> Artifact {
        let db = self.db.lock().unwrap();
        let project = artifact.project.map(|p| p.0 as i64);
        artifact.id = ArtifactId(sync::new_id());
        artifact.versions = 1;
        if db
            .execute(
                "INSERT INTO artifacts (id, project_id, data) VALUES (?1, ?2, '{}')",
                params![artifact.id.0 as i64, project],
            )
            .is_ok()
        {
            let created = now_secs();
            let _ = db.execute(
                "INSERT INTO artifact_versions (artifact_id, version, content, created) \
                 VALUES (?1, 1, ?2, ?3)",
                params![artifact.id.0 as i64, content, created],
            );
            // The artifact first, so a device applying these in order has it before its version.
            self.put_artifact(&db, &artifact);
            self.record_version(&db, artifact.id, 1, content, created);
        }
        artifact
    }

    fn add_version(&self, id: ArtifactId, content: &str) -> Option<u32> {
        let db = self.db.lock().unwrap();
        let mut artifact = Self::artifact_in(&db, id)?;
        let version = artifact.versions + 1;
        let created = now_secs();
        db.execute(
            "INSERT INTO artifact_versions (artifact_id, version, content, created) \
             VALUES (?1, ?2, ?3, ?4)",
            params![id.0 as i64, version, content, created],
        )
        .ok()?;
        artifact.versions = version;
        self.record_version(&db, id, version, content, created);
        self.put_artifact(&db, &artifact);
        Some(version)
    }

    fn get(&self, id: ArtifactId) -> Option<Artifact> {
        Self::artifact_in(&self.db.lock().unwrap(), id)
    }

    fn content(&self, id: ArtifactId, version: u32) -> Option<String> {
        let db = self.db.lock().unwrap();
        db.query_row(
            "SELECT content FROM artifact_versions WHERE artifact_id = ?1 AND version = ?2",
            params![id.0 as i64, version],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten()
    }

    fn all(&self) -> Vec<Artifact> {
        let db = self.db.lock().unwrap();
        let Ok(mut stmt) = db.prepare("SELECT data FROM artifacts ORDER BY id") else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) else {
            return Vec::new();
        };
        rows.filter_map(Result::ok)
            .filter_map(|d| serde_json::from_str(&d).ok())
            .collect()
    }

    fn set_network(&self, id: ArtifactId, on: bool) {
        let db = self.db.lock().unwrap();
        if let Some(mut a) = Self::artifact_in(&db, id) {
            a.network = on;
            self.put_artifact(&db, &a);
        }
    }

    fn remove_project(&self, project: ProjectId) {
        let db = self.db.lock().unwrap();
        self.delete_where(
            &db,
            table::ARTIFACTS,
            "artifacts WHERE project_id = ?1",
            &(project.0 as i64),
        );
    }
}

impl UsageStore for SqliteStore {
    fn record(&self, r: &UsageRecord) {
        let db = self.db.lock().unwrap();
        let result = db.execute(
            "INSERT INTO usage (at, provider, model, user, project_id, thread_id, conversation, \
             duration_ms, input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, \
             cost_usd) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                r.at as i64,
                r.provider,
                r.usage.model,
                r.user.as_str(),
                r.project.map(|p| p.0 as i64),
                r.thread.map(|t| t.0 as i64),
                r.conversation,
                r.duration_ms as i64,
                r.usage.input_tokens as i64,
                r.usage.output_tokens as i64,
                r.usage.cache_read_tokens as i64,
                r.usage.cache_write_tokens as i64,
                r.usage.cost_usd,
            ],
        );
        if let Err(e) = result {
            eprintln!("[clanky] usage: cannot save: {e}");
        }
    }

    fn records(&self, filter: &UsageFilter) -> Vec<UsageRecord> {
        let db = self.db.lock().unwrap();
        let Ok(mut stmt) = db.prepare(
            "SELECT at, provider, model, user, project_id, thread_id, conversation, duration_ms, \
             input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, cost_usd \
             FROM usage WHERE at >= ?1 ORDER BY at",
        ) else {
            return Vec::new();
        };
        let rows = stmt.query_map([filter.since as i64], |row| {
            Ok(UsageRecord {
                at: row.get::<_, i64>(0)? as u64,
                provider: row.get(1)?,
                user: UserId::new(row.get::<_, String>(3)?),
                project: row.get::<_, Option<i64>>(4)?.map(|p| ProjectId(p as u64)),
                thread: row.get::<_, Option<i64>>(5)?.map(|t| ThreadId(t as u64)),
                conversation: row.get(6)?,
                duration_ms: row.get::<_, i64>(7)? as u64,
                usage: Usage {
                    model: row.get(2)?,
                    input_tokens: row.get::<_, i64>(8)? as u64,
                    output_tokens: row.get::<_, i64>(9)? as u64,
                    cache_read_tokens: row.get::<_, i64>(10)? as u64,
                    cache_write_tokens: row.get::<_, i64>(11)? as u64,
                    cost_usd: row.get(12)?,
                },
            })
        });
        match rows {
            Ok(rows) => rows.flatten().filter(|r| filter.matches(r)).collect(),
            Err(_) => Vec::new(),
        }
    }

    fn save_limits(&self, limits: &PlanLimits) {
        let Ok(data) = serde_json::to_string(limits) else {
            return;
        };
        let db = self.db.lock().unwrap();
        let _ = db.execute(
            "INSERT INTO usage_limits (provider, data) VALUES (?1, ?2) \
             ON CONFLICT(provider) DO UPDATE SET data = excluded.data",
            params![limits.provider, data],
        );
    }

    fn load_limits(&self) -> Option<PlanLimits> {
        let db = self.db.lock().unwrap();
        let data: String = db
            .query_row(
                "SELECT data FROM usage_limits ORDER BY rowid DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten()?;
        serde_json::from_str(&data).ok()
    }
}

impl SqliteStore {
    fn json_rows(&self, sql: &str, arg: Option<i64>) -> Vec<Value> {
        let db = self.db.lock().unwrap();
        let Ok(mut stmt) = db.prepare(sql) else {
            return Vec::new();
        };
        let map = |r: &rusqlite::Row| r.get::<_, String>(0);
        let rows = match arg {
            Some(a) => stmt.query_map(params![a], map),
            None => stmt.query_map([], map),
        };
        let Ok(rows) = rows else { return Vec::new() };
        rows.filter_map(Result::ok)
            .filter_map(|d| serde_json::from_str(&d).ok())
            .collect()
    }
}

/// The chat history of one person in the database; what the chat bubble keeps its
/// conversations in.
pub struct ChatHistoryStore {
    db: std::sync::Arc<SqliteStore>,
    owner: UserId,
}

impl ChatHistoryStore {
    pub fn new(db: std::sync::Arc<SqliteStore>, owner: UserId) -> Self {
        Self { db, owner }
    }
}

impl clanky_core::chat::ChatArchive for ChatHistoryStore {
    fn save_chat(&self, chat: &SavedChat) {
        self.db.save_chat(&self.owner, chat);
    }
    fn chats(&self) -> Vec<SavedChat> {
        self.db.chats_of(&self.owner, None)
    }
    fn chat(&self, id: u64) -> Option<SavedChat> {
        self.db.chats_of(&self.owner, Some(id)).pop()
    }
    fn delete_chat(&self, id: u64) {
        self.db.delete_chat(&self.owner, id);
    }
}

impl SqliteStore {
    /// Saves a conversation from the chat bubble: its title and times, and the messages
    /// from `chat.offset` on that are not stored yet.
    pub fn save_chat(&self, owner: &UserId, chat: &SavedChat) {
        let db = self.db.lock().unwrap();
        let id = chat.id as i64;
        let stored_owner: Option<String> = db
            .query_row("SELECT owner FROM chats WHERE id = ?1", params![id], |r| {
                r.get(0)
            })
            .optional()
            .ok()
            .flatten();
        if stored_owner.is_some_and(|o| o != owner.as_str()) {
            return; // someone else's conversation
        }
        let header = json!({
            "id": chat.id,
            "owner": owner.as_str(),
            "title": chat.title,
            "started": chat.started,
            "updated": chat.updated,
        });
        if db
            .execute(
                "INSERT INTO chats (id, owner, data) VALUES (?1, ?2, ?3) \
                 ON CONFLICT (id) DO UPDATE SET data = excluded.data",
                params![id, owner.as_str(), header.to_string()],
            )
            .is_err()
        {
            return;
        }
        self.record(&db, table::CHATS, chat.id, Op::Put, header);
        let stored: usize = db
            .query_row(
                "SELECT COALESCE(MAX(idx) + 1, 0) FROM chat_messages WHERE chat_id = ?1",
                params![id],
                |r| r.get::<_, i64>(0),
            )
            .unwrap_or(0) as usize;
        for (i, m) in chat.messages.iter().enumerate() {
            let index = chat.offset + i;
            if index < stored {
                continue;
            }
            let message_id = sync::new_id();
            let data = json!({
                "chat": chat.id,
                "index": index,
                "author": m.author,
                "text": m.text,
            });
            if db
                .execute(
                    "INSERT INTO chat_messages (id, chat_id, idx, data) VALUES (?1, ?2, ?3, ?4)",
                    params![message_id as i64, id, index as i64, data.to_string()],
                )
                .is_ok()
            {
                self.record(&db, table::CHAT_MESSAGES, message_id, Op::Put, data);
            }
        }
    }

    /// The conversations of `owner` with all their messages; only `only` when given.
    pub fn chats_of(&self, owner: &UserId, only: Option<u64>) -> Vec<SavedChat> {
        let db = self.db.lock().unwrap();
        let only = only.map(|id| id as i64);
        let headers: Vec<Value> = {
            let Ok(mut stmt) =
                db.prepare("SELECT data FROM chats WHERE owner = ?1 AND (?2 IS NULL OR id = ?2)")
            else {
                return Vec::new();
            };
            let rows = stmt.query_map(params![owner.as_str(), only], |r| r.get::<_, String>(0));
            let Ok(rows) = rows else { return Vec::new() };
            rows.filter_map(Result::ok)
                .filter_map(|d| serde_json::from_str(&d).ok())
                .collect()
        };
        let mut messages: std::collections::HashMap<u64, Vec<SavedMessage>> =
            std::collections::HashMap::new();
        if let Ok(mut stmt) = db.prepare(
            "SELECT m.chat_id, m.data FROM chat_messages m JOIN chats c ON c.id = m.chat_id \
             WHERE c.owner = ?1 AND (?2 IS NULL OR c.id = ?2) ORDER BY m.chat_id, m.idx, m.seq",
        ) {
            if let Ok(rows) = stmt.query_map(params![owner.as_str(), only], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            }) {
                for (chat, data) in rows.filter_map(Result::ok) {
                    if let Ok(m) = serde_json::from_str::<SavedMessage>(&data) {
                        messages.entry(chat as u64).or_default().push(m);
                    }
                }
            }
        }
        headers
            .into_iter()
            .filter_map(|h| {
                let id = h["id"].as_u64()?;
                Some(SavedChat {
                    id,
                    title: h["title"].as_str().unwrap_or_default().to_string(),
                    started: h["started"].as_u64().unwrap_or_default(),
                    updated: h["updated"].as_u64().unwrap_or_default(),
                    offset: 0,
                    messages: messages.remove(&id).unwrap_or_default(),
                })
            })
            .collect()
    }

    /// Deletes a conversation of `owner` here and on the other devices.
    pub fn delete_chat(&self, owner: &UserId, id: u64) {
        let db = self.db.lock().unwrap();
        let removed = db
            .execute(
                "DELETE FROM chats WHERE id = ?1 AND owner = ?2",
                params![id as i64, owner.as_str()],
            )
            .unwrap_or(0);
        if removed > 0 {
            let _ = db.execute(
                "DELETE FROM chat_messages WHERE chat_id = ?1",
                params![id as i64],
            );
            self.record(&db, table::CHATS, id, Op::Delete, Value::Null);
        }
    }
}

impl ThreadStore for SqliteStore {
    fn put_thread(&self, thread: &Thread) {
        let db = self.db.lock().unwrap();
        let data = json!(thread);
        if db
            .execute(
                "INSERT INTO threads (id, project_id, data) VALUES (?1, ?2, ?3) \
                 ON CONFLICT (id) DO UPDATE SET data = excluded.data",
                params![
                    thread.id.0 as i64,
                    thread.project.0 as i64,
                    data.to_string()
                ],
            )
            .is_ok()
        {
            self.record(&db, table::THREADS, thread.id.0, Op::Put, data);
        }
    }

    fn add_message(&self, message: &ThreadMessage) {
        let db = self.db.lock().unwrap();
        let id = sync::new_id();
        let data = json!(message);
        if db
            .execute(
                "INSERT INTO thread_messages (id, thread_id, data) VALUES (?1, ?2, ?3)",
                params![id as i64, message.thread.0 as i64, data.to_string()],
            )
            .is_ok()
        {
            self.record(&db, table::THREAD_MESSAGES, id, Op::Put, data);
        }
    }

    fn put_decision(&self, decision: &Decision) {
        let db = self.db.lock().unwrap();
        let data = json!(decision);
        if db
            .execute(
                "INSERT INTO decisions (id, thread_id, data) VALUES (?1, ?2, ?3) \
                 ON CONFLICT (id) DO UPDATE SET data = excluded.data",
                params![
                    decision.id as i64,
                    decision.thread.map_or(0, |t| t.0 as i64),
                    data.to_string()
                ],
            )
            .is_ok()
        {
            self.record(&db, table::DECISIONS, decision.id, Op::Put, data);
        }
    }

    fn load_threads(&self) -> (Vec<Thread>, Vec<ThreadMessage>, Vec<Decision>) {
        fn parse<T: serde::de::DeserializeOwned>(rows: Vec<Value>) -> Vec<T> {
            rows.into_iter()
                .filter_map(|v| serde_json::from_value(v).ok())
                .collect()
        }
        (
            parse(self.json_rows("SELECT data FROM threads ORDER BY id", None)),
            parse(self.json_rows("SELECT data FROM thread_messages ORDER BY seq", None)),
            parse(self.json_rows("SELECT data FROM decisions ORDER BY id", None)),
        )
    }

    fn add_chat_line(&self, project: ProjectId, line: &Value) {
        let db = self.db.lock().unwrap();
        let id = sync::new_id();
        let mut data = line.clone();
        data["project"] = json!(project.0);
        if db
            .execute(
                "INSERT INTO chat_lines (id, project_id, data) VALUES (?1, ?2, ?3)",
                params![id as i64, project.0 as i64, data.to_string()],
            )
            .is_ok()
        {
            self.record(&db, table::CHAT_LINES, id, Op::Put, data);
        }
    }

    fn remove_project(&self, project: ProjectId) {
        let db = self.db.lock().unwrap();
        let p = project.0 as i64;
        let _ = db.execute(
            "DELETE FROM thread_messages WHERE thread_id IN \
             (SELECT id FROM threads WHERE project_id = ?1)",
            params![p],
        );
        self.delete_where(
            &db,
            table::DECISIONS,
            "decisions WHERE json_extract(data, '$.project') = ?1",
            &p,
        );
        self.delete_where(&db, table::THREADS, "threads WHERE project_id = ?1", &p);
        let _ = db.execute("DELETE FROM chat_lines WHERE project_id = ?1", params![p]);
    }

    fn chat_lines(&self, project: ProjectId) -> Vec<Value> {
        self.json_rows(
            "SELECT data FROM chat_lines WHERE project_id = ?1 ORDER BY seq",
            Some(project.0 as i64),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::{Assurance, Principal, Role};
    use crate::project::{ProjectService, Source};
    use std::sync::Arc;

    fn owner() -> Principal {
        Principal {
            user: UserId::new("o"),
            role: Role::Owner,
            assurance: Assurance::Verified,
            display_name: "o".into(),
        }
    }

    #[test]
    fn ids_too_big_for_javascript_are_shrunk_once() {
        let path = std::env::temp_dir().join(format!("clanky-ids-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let big: u64 = 6672939324288769462;
        let small = big >> 11;
        {
            let db = Connection::open(&path).unwrap();
            db.execute_batch(SCHEMA).unwrap();
            let data = format!(
                r#"{{"id":{big},"name":"Clanky","owner":"o","instructions":"","sources":[],"members":[],"include_household":false,"archived":false}}"#
            );
            db.execute(
                "INSERT INTO projects (id, data) VALUES (?1, ?2)",
                params![big as i64, data],
            )
            .unwrap();
            db.execute(
                "INSERT INTO memories (id, scope, project_id, owner, text, created) \
                 VALUES (7, 'project', ?1, 'o', 'remember', 0)",
                params![big as i64],
            )
            .unwrap();
        }
        for _ in 0..2 {
            let store = Arc::new(SqliteStore::open(&path).unwrap());
            let svc = ProjectService::new(store.clone(), store.clone());
            let list = svc.list(&owner(), true);
            assert_eq!(list.len(), 1);
            assert_eq!(list[0].id, ProjectId(small));
            assert_eq!(list[0].name, "Clanky");
            let memories = store.list(
                &UserScope::in_project(&owner(), &list[0]),
                Scope::Project(ProjectId(small)),
            );
            assert_eq!(memories.len(), 1);
        }
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn memories_and_projects_survive_reopening() {
        let path = std::env::temp_dir().join(format!("clanky-test-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let id;
        {
            let store = Arc::new(SqliteStore::open(&path).unwrap());
            let svc = ProjectService::new(store.clone(), store.clone());
            let project = svc.create(&owner(), "Clanky").unwrap();
            let project = svc
                .add_source(
                    &owner(),
                    project.id,
                    Source::Folder {
                        path: "/notes".into(),
                    },
                )
                .unwrap();
            id = project.id;
            let scope = UserScope::in_project(&owner(), &project);
            store
                .remember(&scope, Scope::Project(id), "Branches use feat/ names")
                .unwrap();
            store
                .remember(&UserScope::of(&owner()), Scope::Private, "Likes tea")
                .unwrap();
        }
        let store = Arc::new(SqliteStore::open(&path).unwrap());
        let svc = ProjectService::new(store.clone(), store.clone());
        let project = svc.get(&owner(), id).unwrap();
        assert_eq!(project.name, "Clanky");
        assert_eq!(project.sources.len(), 1);
        let in_project = UserScope::in_project(&owner(), &project);
        assert_eq!(store.recall(&in_project, "branches", 5).len(), 1);
        assert!(store
            .recall(&UserScope::of(&owner()), "branches", 5)
            .is_empty());
        assert_eq!(store.recall(&UserScope::of(&owner()), "tea", 5).len(), 1);

        svc.delete(&owner(), id).unwrap();
        assert!(store.recall(&in_project, "branches", 5).is_empty());
        assert!(svc.list(&owner(), true).is_empty());
        drop(svc);
        drop(store);
        for ext in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{ext}", path.display()));
        }
    }

    #[test]
    fn artifact_versions_are_stored() {
        use crate::artifact::{ArtifactKind, ArtifactService};
        let store = Arc::new(SqliteStore::in_memory().unwrap());
        let projects = Arc::new(
            ProjectService::new(store.clone(), store.clone()).with_artifacts(store.clone()),
        );
        let svc = ArtifactService::new(store.clone(), projects.clone());
        let project = projects.create(&owner(), "Site").unwrap();
        let a = svc
            .create(
                &owner(),
                Some(project.id),
                "Home",
                ArtifactKind::Html,
                "<h1>1</h1>",
            )
            .unwrap();
        svc.update(&owner(), a.id, "<h1>2</h1>").unwrap();
        let (a, latest) = svc.read(&owner(), a.id, None).unwrap();
        assert_eq!((a.versions, latest.as_str()), (2, "<h1>2</h1>"));
        assert_eq!(svc.read(&owner(), a.id, Some(1)).unwrap().1, "<h1>1</h1>");
        assert!(svc.set_network(&owner(), a.id, true).unwrap().network);
        projects.delete(&owner(), project.id).unwrap();
        assert!(ArtifactStore::get(&*store, a.id).is_none());
        assert!(store.content(a.id, 1).is_none());
    }

    #[test]
    fn rights_are_checked_like_the_memory_store() {
        let store = SqliteStore::in_memory().unwrap();
        let guest = UserScope::of(&Principal::guest());
        assert!(store.remember(&guest, Scope::Private, "x").is_err());
        let me = UserScope::of(&owner());
        let m = store.remember(&me, Scope::Private, "Secret").unwrap();
        assert_eq!(store.forget(&guest, m.id), Ok(false));
        assert_eq!(store.forget(&me, m.id), Ok(true));
        assert_eq!(store.purge_user(&UserId::new("o")), 0);

        let m = store.remember(&me, Scope::Private, "Likes tea").unwrap();
        assert_eq!(m.origin, Origin::Clanky);
        assert!(store.edit(&guest, m.id, "x").is_err());
        let m = store.edit(&me, m.id, "Likes green tea").unwrap();
        assert_eq!(m.origin, Origin::Person);
        assert_eq!(store.list(&me, Scope::Private)[0].text, "Likes green tea");
        assert!(store.list(&guest, Scope::Private).is_empty());
    }

    #[test]
    fn usage_and_limits_survive_reopening() {
        use crate::usage::{LimitWindow, UsageService};
        let path = std::env::temp_dir().join(format!("clanky-usage-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        {
            let db = Arc::new(SqliteStore::open(&path).unwrap());
            let svc = UsageService::new(db);
            svc.record(UsageRecord {
                at: 1_000,
                provider: "claude-cli".into(),
                user: UserId::new("owner"),
                project: Some(ProjectId(2)),
                thread: Some(ThreadId(3)),
                conversation: "desktop".into(),
                duration_ms: 1_500,
                usage: Usage {
                    model: Some("claude-opus-5-5".into()),
                    input_tokens: 10,
                    output_tokens: 20,
                    cache_read_tokens: 30,
                    cache_write_tokens: 40,
                    cost_usd: Some(0.25),
                },
            });
            svc.set_limits(PlanLimits {
                provider: "claude-cli".into(),
                windows: vec![LimitWindow {
                    kind: "five_hour".into(),
                    utilization: Some(0.5),
                    resets_at: Some(2_000),
                    status: "allowed".into(),
                }],
                updated: 1_000,
            });
        }
        let svc = UsageService::new(Arc::new(SqliteStore::open(&path).unwrap()));
        let rows = svc.records(&UsageFilter::default());
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].usage.cache_write_tokens, 40);
        assert_eq!(rows[0].thread, Some(ThreadId(3)));
        assert_eq!(svc.limits().unwrap().windows[0].utilization, Some(0.5));
        assert!(svc
            .records(&UsageFilter {
                since: 1_001,
                ..UsageFilter::default()
            })
            .is_empty());
        let _ = std::fs::remove_file(&path);
    }

    /// Pushes `from`'s outbox into `to`, like a device and the hub would.
    fn sync_into(from: &SqliteStore, to: &SqliteStore) {
        let out = from.outbox();
        for l in &out {
            to.apply(&l.change).unwrap();
        }
        if let Some(last) = out.last() {
            from.mark_pushed(last.seq);
        }
    }

    #[test]
    fn two_devices_converge() {
        use crate::artifact::{ArtifactKind, ArtifactService};
        let a = Arc::new(SqliteStore::in_memory().unwrap());
        let b = Arc::new(SqliteStore::in_memory().unwrap());
        assert_ne!(a.device(), b.device());
        let projects_a =
            Arc::new(ProjectService::new(a.clone(), a.clone()).with_artifacts(a.clone()));
        let projects_b =
            Arc::new(ProjectService::new(b.clone(), b.clone()).with_artifacts(b.clone()));
        let project = projects_a.create(&owner(), "Clanky").unwrap();
        let scope = UserScope::in_project(&owner(), &project);
        let memory = a
            .remember(&scope, Scope::Project(project.id), "Use feat/ branches")
            .unwrap();
        let arts_a = ArtifactService::new(a.clone(), projects_a.clone());
        let art = arts_a
            .create(
                &owner(),
                Some(project.id),
                "Card",
                ArtifactKind::Html,
                "<p>1</p>",
            )
            .unwrap();
        arts_a.update(&owner(), art.id, "<p>2</p>").unwrap();

        sync_into(&a, &b);
        assert!(a.outbox().is_empty());
        let on_b = projects_b.get(&owner(), project.id).unwrap();
        assert_eq!(on_b.name, "Clanky");
        let scope_b = UserScope::in_project(&owner(), &on_b);
        assert_eq!(
            b.list(&scope_b, Scope::Project(project.id))[0].text,
            "Use feat/ branches"
        );
        let arts_b = ArtifactService::new(b.clone(), projects_b.clone());
        let (on_b, latest) = arts_b.read(&owner(), art.id, None).unwrap();
        assert_eq!((on_b.versions, latest.as_str()), (2, "<p>2</p>"));
        // Applying the same changes again changes nothing and records nothing.
        assert!(b.outbox().is_empty());

        // Both edit the memory in the same instant; the newest stamp wins on both
        // devices (the device id breaks a tie).
        a.edit(&scope, memory.id, "Use fix/ for fixes").unwrap();
        b.edit(&scope_b, memory.id, "Use feat/ and fix/").unwrap();
        let stamp_a = a.outbox().last().unwrap().change.stamp.clone();
        let stamp_b = b.outbox().last().unwrap().change.stamp.clone();
        let winner = if stamp_a > stamp_b {
            "Use fix/ for fixes"
        } else {
            "Use feat/ and fix/"
        };
        sync_into(&a, &b);
        sync_into(&b, &a);
        assert_eq!(a.list(&scope, Scope::Project(project.id))[0].text, winner);
        assert_eq!(b.list(&scope_b, Scope::Project(project.id))[0].text, winner);

        // Both add version 3: both are kept.
        arts_a.update(&owner(), art.id, "<p>3a</p>").unwrap();
        arts_b.update(&owner(), art.id, "<p>3b</p>").unwrap();
        sync_into(&a, &b);
        sync_into(&b, &a);
        assert_eq!(arts_a.read(&owner(), art.id, None).unwrap().0.versions, 4);
        assert_eq!(arts_b.read(&owner(), art.id, None).unwrap().0.versions, 4);

        // A delete stays deleted when an older put arrives later.
        let old_put = b
            .changes_after(0)
            .into_iter()
            .rev()
            .find(|l| l.change.table == table::PROJECTS)
            .unwrap();
        projects_a.delete(&owner(), project.id).unwrap();
        sync_into(&a, &b);
        assert!(projects_b.get(&owner(), project.id).is_err());
        assert!(!b.apply(&old_put.change).unwrap());
        assert!(projects_b.get(&owner(), project.id).is_err());
        assert!(b.list(&scope_b, Scope::Project(project.id)).is_empty());
        assert!(ArtifactStore::get(&*b, art.id).is_none());
    }

    #[test]
    fn chat_history_is_saved_incrementally_and_syncs() {
        use clanky_core::chat::{Author, ChatArchive};
        let msg = |author, t: &str| SavedMessage {
            author,
            text: t.into(),
        };
        let a = Arc::new(SqliteStore::in_memory().unwrap());
        let b = SqliteStore::in_memory().unwrap();
        let me = UserId::new("owner");
        let history = ChatHistoryStore::new(a.clone(), me.clone());
        let mut chat = SavedChat {
            id: 42,
            title: "Hi".into(),
            started: 10,
            updated: 10,
            offset: 0,
            messages: vec![msg(Author::You, "Hi"), msg(Author::Clanky, "Hello")],
        };
        history.save_chat(&chat);
        chat.updated = 20;
        chat.messages.push(msg(Author::You, "Again"));
        history.save_chat(&chat);
        // Only what's new is added, also when the oldest messages are no longer sent.
        chat.offset = 2;
        chat.messages = vec![msg(Author::You, "Again"), msg(Author::Clanky, "Yes")];
        history.save_chat(&chat);

        let saved = history.chat(42).unwrap();
        assert_eq!(saved.updated, 20);
        let texts: Vec<_> = saved.messages.iter().map(|m| m.text.as_str()).collect();
        assert_eq!(texts, ["Hi", "Hello", "Again", "Yes"]);
        assert!(a.chats_of(&UserId::new("someone"), None).is_empty());

        for l in a.outbox() {
            b.apply(&l.change).unwrap();
        }
        let synced = b.chats_of(&me, Some(42));
        assert_eq!(synced.len(), 1);
        assert_eq!(synced[0].messages.len(), 4);

        let pushed = a.last_seq();
        history.delete_chat(42);
        assert!(history.chats().is_empty());
        for l in a.outbox().into_iter().filter(|l| l.seq > pushed) {
            b.apply(&l.change).unwrap();
        }
        assert!(b.chats_of(&me, None).is_empty());
    }

    #[test]
    fn chat_lines_are_kept_and_sync() {
        let a = SqliteStore::in_memory().unwrap();
        let b = SqliteStore::in_memory().unwrap();
        let project = ProjectId(7);
        a.add_chat_line(
            project,
            &json!({ "author": "you", "text": "Hi", "thread": null }),
        );
        a.add_chat_line(
            project,
            &json!({ "author": "clanky", "text": "Hello", "thread": null }),
        );
        assert_eq!(a.chat_lines(project).len(), 2);
        assert!(a.chat_lines(ProjectId(8)).is_empty());
        sync_into(&a, &b);
        let lines = b.chat_lines(project);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[1]["text"], "Hello");
        // Applying the same lines again adds nothing.
        for l in a.changes_after(0) {
            b.apply(&l.change).unwrap();
        }
        assert_eq!(b.chat_lines(project).len(), 2);
    }
}
