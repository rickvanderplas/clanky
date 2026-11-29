//! SQLite storage for memories, projects, artifacts and usage (ADR 0001 section 9, ADR 0003).
//!
//! One database file in the app data directory. Access rules stay in [`UserScope`] and
//! [`crate::project::ProjectService`]; this module only stores rows.

use crate::artifact::{Artifact, ArtifactId, ArtifactStore};
use crate::identity::UserId;
use crate::memory::{rank, Memory, MemoryError, MemoryStore, Origin, Scope, UserScope};
use crate::project::{Project, ProjectId, ProjectStore};
use crate::thread::ThreadId;
use crate::usage::{PlanLimits, Usage, UsageFilter, UsageRecord, UsageStore};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS memories (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    scope      TEXT    NOT NULL,          -- private | household | project
    project_id INTEGER,                   -- set for project memories
    owner      TEXT    NOT NULL,
    text       TEXT    NOT NULL,
    created    INTEGER NOT NULL,          -- unix seconds
    origin     TEXT    NOT NULL DEFAULT 'clanky'
);
CREATE INDEX IF NOT EXISTS memories_project ON memories(project_id);
CREATE TABLE IF NOT EXISTS projects (
    id   INTEGER PRIMARY KEY AUTOINCREMENT,
    data TEXT NOT NULL                    -- Project as JSON
);
CREATE TABLE IF NOT EXISTS artifacts (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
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
";

pub struct SqliteStore {
    db: Mutex<Connection>,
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
        db.pragma_update(None, "foreign_keys", "ON")?;
        db.execute_batch(SCHEMA)?;
        // Databases from before memories had an origin.
        let _ = db.execute(
            "ALTER TABLE memories ADD COLUMN origin TEXT NOT NULL DEFAULT 'clanky'",
            [],
        );
        Ok(Self { db: Mutex::new(db) })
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
        let (kind, project) = scope_columns(scope);
        let db = self.db.lock().unwrap();
        db.execute(
            "INSERT INTO memories (scope, project_id, owner, text, created, origin) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                kind,
                project,
                who.user().as_str(),
                text,
                secs,
                origin.as_str()
            ],
        )
        .map_err(err)?;
        Ok(Memory {
            id: db.last_insert_rowid() as u64,
            scope,
            owner: who.user().clone(),
            text: text.to_string(),
            created: UNIX_EPOCH + Duration::from_secs(secs as u64),
            origin,
        })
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
        Ok(n > 0)
    }

    fn purge_user(&self, user: &UserId) -> usize {
        let db = self.db.lock().unwrap();
        db.execute(
            "DELETE FROM memories WHERE scope = 'private' AND owner = ?1",
            params![user.as_str()],
        )
        .unwrap_or(0)
    }

    fn purge_project(&self, project: ProjectId) -> usize {
        let db = self.db.lock().unwrap();
        db.execute(
            "DELETE FROM memories WHERE scope = 'project' AND project_id = ?1",
            params![project.0 as i64],
        )
        .unwrap_or(0)
    }
}

fn to_json(p: &Project) -> String {
    serde_json::to_string(p).unwrap_or_default()
}

impl ProjectStore for SqliteStore {
    fn insert(&self, mut project: Project) -> Project {
        let db = self.db.lock().unwrap();
        if db
            .execute("INSERT INTO projects (data) VALUES ('{}')", [])
            .is_ok()
        {
            project.id = ProjectId(db.last_insert_rowid() as u64);
            let _ = db.execute(
                "UPDATE projects SET data = ?1 WHERE id = ?2",
                params![to_json(&project), project.id.0 as i64],
            );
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
        let _ = db.execute(
            "UPDATE projects SET data = ?1 WHERE id = ?2",
            params![to_json(&project), project.id.0 as i64],
        );
    }

    fn remove(&self, id: ProjectId) -> bool {
        let db = self.db.lock().unwrap();
        db.execute("DELETE FROM projects WHERE id = ?1", params![id.0 as i64])
            .map(|n| n > 0)
            .unwrap_or(false)
    }
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

impl SqliteStore {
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
        if db
            .execute(
                "INSERT INTO artifacts (project_id, data) VALUES (?1, '{}')",
                params![project],
            )
            .is_ok()
        {
            artifact.id = ArtifactId(db.last_insert_rowid() as u64);
            artifact.versions = 1;
            let _ = db.execute(
                "INSERT INTO artifact_versions (artifact_id, version, content, created) \
                 VALUES (?1, 1, ?2, ?3)",
                params![artifact.id.0 as i64, content, now_secs()],
            );
            Self::save_artifact(&db, &artifact);
        }
        artifact
    }

    fn add_version(&self, id: ArtifactId, content: &str) -> Option<u32> {
        let db = self.db.lock().unwrap();
        let mut artifact = Self::artifact_in(&db, id)?;
        let version = artifact.versions + 1;
        db.execute(
            "INSERT INTO artifact_versions (artifact_id, version, content, created) \
             VALUES (?1, ?2, ?3, ?4)",
            params![id.0 as i64, version, content, now_secs()],
        )
        .ok()?;
        artifact.versions = version;
        Self::save_artifact(&db, &artifact);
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
            Self::save_artifact(&db, &a);
        }
    }

    fn remove_project(&self, project: ProjectId) {
        let db = self.db.lock().unwrap();
        let _ = db.execute(
            "DELETE FROM artifacts WHERE project_id = ?1",
            params![project.0 as i64],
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
}
