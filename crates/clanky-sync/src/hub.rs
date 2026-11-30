//! The hub's rules (ADR 0004): pairing, device tokens, rights, and the order of changes.
//! The hub's data is an ordinary [`SqliteStore`]; devices and pairing codes live in a
//! small database of their own next to it.

use crate::protocol::{DeviceInfo, PairResponse, PairingCode, PullResponse, Sequenced};
use clanky_agent::project::{Project, ProjectId, ProjectRole, ProjectStore};
use clanky_agent::sync::{table, Change, Op};
use clanky_agent::{Principal, Role, SqliteStore};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS devices (
    id         TEXT    PRIMARY KEY,
    name       TEXT    NOT NULL,
    principal  TEXT    NOT NULL,     -- who the device acts for, as JSON
    token_hash TEXT    NOT NULL UNIQUE,
    created    INTEGER NOT NULL,
    last_seen  INTEGER NOT NULL DEFAULT 0,
    revoked    INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS pairing_codes (
    code_hash TEXT    PRIMARY KEY,
    principal TEXT    NOT NULL,
    expires   INTEGER NOT NULL
);
";

/// How long a pairing code works.
pub const CODE_LIFETIME: Duration = Duration::from_secs(10 * 60);
/// At most this many changes per pull.
const PULL_LIMIT: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HubError {
    /// Missing, wrong or revoked token.
    Unauthorized,
    /// Unknown or expired pairing code.
    BadCode,
    NotFound,
    BadRequest(String),
    Storage(String),
}

impl std::fmt::Display for HubError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unauthorized => f.write_str("this device is not paired, or was revoked"),
            Self::BadCode => f.write_str("the pairing code is wrong or has expired"),
            Self::NotFound => f.write_str("not found"),
            Self::BadRequest(why) => f.write_str(why),
            Self::Storage(e) => write!(f, "storage: {e}"),
        }
    }
}

impl std::error::Error for HubError {}

impl From<rusqlite::Error> for HubError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Storage(e.to_string())
    }
}

/// A paired device and the person it acts for.
#[derive(Debug, Clone)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub principal: Principal,
}

pub struct Hub {
    name: String,
    data: Arc<SqliteStore>,
    devices: Mutex<Connection>,
    /// Bumped on every accepted push; pulls that wait sleep on it.
    pushed: (Mutex<u64>, Condvar),
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn hash(secret: &str) -> String {
    Sha256::digest(secret.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn random_bytes<const N: usize>() -> [u8; N] {
    let mut buf = [0u8; N];
    getrandom::getrandom(&mut buf).expect("the OS has no randomness");
    buf
}

/// A code like `K7Q4-9MZD`, from letters and digits that are hard to mix up.
fn new_code() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let raw = random_bytes::<8>();
    let chars: String = raw
        .iter()
        .map(|b| ALPHABET[*b as usize % ALPHABET.len()] as char)
        .collect();
    format!("{}-{}", &chars[..4], &chars[4..])
}

/// Codes are typed by people: ignore case, spaces and the dash.
fn normalise_code(code: &str) -> String {
    code.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

impl Hub {
    /// `data` is the hub's Clanky database; `devices` the file for devices and codes.
    pub fn open(name: &str, data: Arc<SqliteStore>, devices: &Path) -> Result<Self, HubError> {
        Self::with_connection(name, data, Connection::open(devices)?)
    }

    /// A hub whose devices live only in memory; for tests.
    pub fn in_memory(name: &str, data: Arc<SqliteStore>) -> Result<Self, HubError> {
        Self::with_connection(name, data, Connection::open_in_memory()?)
    }

    fn with_connection(
        name: &str,
        data: Arc<SqliteStore>,
        db: Connection,
    ) -> Result<Self, HubError> {
        db.execute_batch(SCHEMA)?;
        Ok(Self {
            name: name.to_string(),
            data,
            devices: Mutex::new(db),
            pushed: (Mutex::new(0), Condvar::new()),
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// The newest sequence number on the hub.
    pub fn seq(&self) -> i64 {
        self.data.last_seq()
    }

    /// A one-time code that pairs a new device for `principal`.
    pub fn create_code(&self, principal: &Principal) -> Result<PairingCode, HubError> {
        let code = new_code();
        let expires = now() + CODE_LIFETIME.as_secs();
        let db = self.devices.lock().unwrap();
        db.execute(
            "DELETE FROM pairing_codes WHERE expires < ?1",
            params![now() as i64],
        )?;
        db.execute(
            "INSERT INTO pairing_codes (code_hash, principal, expires) VALUES (?1, ?2, ?3)",
            params![
                hash(&normalise_code(&code)),
                serde_json::to_string(principal).unwrap_or_default(),
                expires as i64
            ],
        )?;
        Ok(PairingCode { code, expires })
    }

    /// Exchanges a pairing code for a device token. The code works once.
    pub fn pair(&self, code: &str, device_name: &str) -> Result<PairResponse, HubError> {
        let db = self.devices.lock().unwrap();
        let code_hash = hash(&normalise_code(code));
        let row: Option<(String, i64)> = db
            .query_row(
                "SELECT principal, expires FROM pairing_codes WHERE code_hash = ?1",
                params![code_hash],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        db.execute(
            "DELETE FROM pairing_codes WHERE code_hash = ?1",
            params![code_hash],
        )?;
        let Some((principal, expires)) = row else {
            return Err(HubError::BadCode);
        };
        if (expires as u64) < now() {
            return Err(HubError::BadCode);
        }
        let device_id: String = random_bytes::<8>()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let token: String = random_bytes::<32>()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let name = device_name.trim();
        let name = if name.is_empty() { "New device" } else { name };
        db.execute(
            "INSERT INTO devices (id, name, principal, token_hash, created) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![device_id, name.chars().take(60).collect::<String>(), principal, hash(&token), now() as i64],
        )?;
        Ok(PairResponse {
            device_id,
            token,
            server_name: self.name.clone(),
        })
    }

    /// The device a token belongs to; refuses revoked devices.
    pub fn authenticate(&self, token: &str) -> Result<Device, HubError> {
        let db = self.devices.lock().unwrap();
        let row: Option<(String, String, String)> = db
            .query_row(
                "SELECT id, name, principal FROM devices WHERE token_hash = ?1 AND revoked = 0",
                params![hash(token)],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let (id, name, principal) = row.ok_or(HubError::Unauthorized)?;
        let principal = serde_json::from_str(&principal).map_err(|_| HubError::Unauthorized)?;
        db.execute(
            "UPDATE devices SET last_seen = ?1 WHERE id = ?2",
            params![now() as i64, id],
        )?;
        Ok(Device {
            id,
            name,
            principal,
        })
    }

    /// The devices of the same person.
    pub fn devices(&self, me: &Device) -> Result<Vec<DeviceInfo>, HubError> {
        let db = self.devices.lock().unwrap();
        let mut stmt = db.prepare(
            "SELECT id, name, principal, last_seen FROM devices WHERE revoked = 0 ORDER BY created",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })?;
        Ok(rows
            .filter_map(Result::ok)
            .filter(|(_, _, p, _)| {
                serde_json::from_str::<Principal>(p).is_ok_and(|p| p.user == me.principal.user)
            })
            .map(|(id, name, _, last_seen)| DeviceInfo {
                this_device: id == me.id,
                id,
                name,
                last_seen: last_seen.max(0) as u64,
            })
            .collect())
    }

    /// Revokes one of the same person's devices. Its own copy stays on that device.
    pub fn revoke(&self, me: &Device, id: &str) -> Result<(), HubError> {
        if !self.devices(me)?.iter().any(|d| d.id == id) {
            return Err(HubError::NotFound);
        }
        let db = self.devices.lock().unwrap();
        db.execute("UPDATE devices SET revoked = 1 WHERE id = ?1", params![id])?;
        Ok(())
    }

    /// Renames the calling device, as its owner sees it in the device list.
    pub fn rename(&self, me: &Device, name: &str) -> Result<(), HubError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(HubError::BadRequest("a device needs a name".into()));
        }
        let db = self.devices.lock().unwrap();
        db.execute(
            "UPDATE devices SET name = ?1 WHERE id = ?2",
            params![name.chars().take(60).collect::<String>(), me.id],
        )?;
        Ok(())
    }

    /// Takes changes from a device. Returns (accepted, refused): a change is refused
    /// when the device's person may not make it; an older change than the hub has is
    /// accepted but changes nothing.
    pub fn push(&self, me: &Device, changes: &[Change]) -> Result<(usize, usize), HubError> {
        let (mut accepted, mut refused) = (0, 0);
        for change in changes {
            if !self.may(&me.principal, change, true) {
                refused += 1;
                continue;
            }
            self.data
                .apply(change)
                .map_err(|e| HubError::Storage(e.to_string()))?;
            accepted += 1;
        }
        let (lock, wake) = &self.pushed;
        *lock.lock().unwrap() += 1;
        wake.notify_all();
        Ok((accepted, refused))
    }

    /// Changes after `after` that the device's person may read. With `wait`, blocks up
    /// to that long for new changes when there are none yet.
    pub fn pull(&self, me: &Device, after: i64, wait: Duration) -> PullResponse {
        if wait > Duration::ZERO && self.data.last_seq() <= after {
            let (lock, wake) = &self.pushed;
            let guard = lock.lock().unwrap();
            let start = *guard;
            let _ = wake
                .wait_timeout_while(guard, wait, |n| {
                    *n == start && self.data.last_seq() <= after
                })
                .unwrap();
        }
        let all = self.data.changes_after(after);
        let more = all.len() > PULL_LIMIT;
        let mut seq = after;
        let mut changes = Vec::new();
        for logged in all.into_iter().take(PULL_LIMIT) {
            seq = logged.seq;
            if self.may(&me.principal, &logged.change, false) {
                changes.push(Sequenced {
                    seq: logged.seq,
                    change: logged.change,
                });
            }
        }
        PullResponse { changes, seq, more }
    }

    /// Whether `who` may read (or, with `write`, make) a change. Checks the record as
    /// it was here and as the change would leave it, so nothing moves out of reach.
    pub fn may(&self, who: &Principal, change: &Change, write: bool) -> bool {
        if !who.is_verified() || who.role == Role::Guest {
            return false;
        }
        let before = self.data.last_payload(&change.table, change.record);
        let after = (change.op == Op::Put).then_some(&change.payload);
        if before.is_none() && after.is_none() {
            // A delete of something the hub never had reveals nothing.
            return !write;
        }
        let allowed = [before.as_ref(), after]
            .into_iter()
            .flatten()
            .all(|payload| self.may_payload(who, change, payload, write));
        allowed
    }

    fn may_payload(&self, who: &Principal, change: &Change, p: &Value, write: bool) -> bool {
        let in_project = |project: Option<u64>, owner: Option<&str>| -> bool {
            match project {
                Some(id) => self
                    .project_role(who, ProjectId(id))
                    .is_some_and(|r| !write || r.can_write()),
                None => owner.is_some_and(|o| o == who.user.as_str()),
            }
        };
        match change.table.as_str() {
            table::MEMORIES => match p["scope"].as_str() {
                Some("private") => p["owner"].as_str() == Some(who.user.as_str()),
                Some("household") => true,
                Some("project") => in_project(p["project_id"].as_u64(), None),
                _ => false,
            },
            table::PROJECTS => serde_json::from_value::<Project>(p.clone())
                .ok()
                .and_then(|project| project.role_of(who))
                .is_some_and(|r| !write || r.can_write()),
            table::ARTIFACTS => in_project(p["project"].as_u64(), p["owner"].as_str()),
            table::ARTIFACT_VERSIONS => {
                let artifact = self.data.last_payload(table::ARTIFACTS, change.record);
                artifact.is_some_and(|a| in_project(a["project"].as_u64(), a["owner"].as_str()))
            }
            table::THREADS | table::DECISIONS | table::CHAT_LINES => {
                in_project(p["project"].as_u64(), None)
            }
            table::THREAD_MESSAGES => p["thread"]
                .as_u64()
                .and_then(|t| self.data.last_payload(table::THREADS, t))
                .is_some_and(|t| in_project(t["project"].as_u64(), None)),
            table::CHATS => p["owner"].as_str() == Some(who.user.as_str()),
            table::CHAT_MESSAGES => p["chat"]
                .as_u64()
                .and_then(|c| self.data.last_payload(table::CHATS, c))
                .is_some_and(|c| c["owner"].as_str() == Some(who.user.as_str())),
            table::SETTINGS => !write || who.role == Role::Owner,
            _ => false,
        }
    }

    /// The person's role in a project as the hub has it, or as it was before it was
    /// deleted, so the deletes of its contents still reach its members.
    fn project_role(&self, who: &Principal, id: ProjectId) -> Option<ProjectRole> {
        ProjectStore::get(&*self.data, id)
            .or_else(|| {
                self.data
                    .last_payload(table::PROJECTS, id.0)
                    .and_then(|p| serde_json::from_value(p).ok())
            })
            .and_then(|p: Project| p.role_of(who))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clanky_agent::memory::{MemoryStore, Scope, UserScope};
    use clanky_agent::project::ProjectService;

    fn person(user: &str, role: Role) -> Principal {
        Principal {
            user: clanky_agent::UserId::new(user),
            role,
            assurance: clanky_agent::Assurance::Verified,
            display_name: user.into(),
        }
    }

    fn paired(hub: &Hub, who: &Principal, name: &str) -> Device {
        let code = hub.create_code(who).unwrap();
        let pair = hub
            .pair(&code.code.to_lowercase().replace('-', " "), name)
            .unwrap();
        hub.authenticate(&pair.token).unwrap()
    }

    fn push_all(hub: &Hub, from: &Device, store: &SqliteStore) {
        let out = store.outbox();
        let changes: Vec<_> = out.iter().map(|l| l.change.clone()).collect();
        let (_, refused) = hub.push(from, &changes).unwrap();
        assert_eq!(refused, 0);
        store.mark_pushed(out.last().map_or(0, |l| l.seq));
    }

    fn pull_all(hub: &Hub, to: &Device, store: &SqliteStore, after: i64) -> i64 {
        let pulled = hub.pull(to, after, Duration::ZERO);
        for s in &pulled.changes {
            store.apply(&s.change).unwrap();
        }
        pulled.seq
    }

    #[test]
    fn pairing_codes_work_once_and_tokens_can_be_revoked() {
        let hub = Hub::in_memory("Home", Arc::new(SqliteStore::in_memory().unwrap())).unwrap();
        let owner = person("owner", Role::Owner);
        let code = hub.create_code(&owner).unwrap();
        assert_eq!(code.code.len(), 9);
        let pair = hub.pair(&code.code, "Desktop").unwrap();
        assert!(matches!(
            hub.pair(&code.code, "Again"),
            Err(HubError::BadCode)
        ));
        let desktop = hub.authenticate(&pair.token).unwrap();
        assert_eq!(desktop.name, "Desktop");
        let laptop = paired(&hub, &owner, "Laptop");
        let devices = hub.devices(&desktop).unwrap();
        assert_eq!(devices.len(), 2);
        assert!(devices[0].this_device);
        hub.revoke(&desktop, &laptop.id).unwrap();
        assert_eq!(hub.devices(&desktop).unwrap().len(), 1);
        assert!(hub.authenticate("not a token").is_err());
        // Someone else's device can't be revoked.
        let kid = paired(&hub, &person("kid", Role::Member), "Tablet");
        assert_eq!(hub.revoke(&kid, &desktop.id), Err(HubError::NotFound));
    }

    #[test]
    fn devices_get_what_their_person_may_read() {
        let hub_data = Arc::new(SqliteStore::in_memory().unwrap());
        let hub = Hub::in_memory("Home", hub_data).unwrap();
        let owner = person("owner", Role::Owner);
        let kid = person("kid", Role::Member);
        let desktop = paired(&hub, &owner, "Desktop");
        let laptop = paired(&hub, &owner, "Laptop");
        let tablet = paired(&hub, &kid, "Tablet");

        let a = Arc::new(SqliteStore::in_memory().unwrap());
        let projects = ProjectService::new(a.clone(), a.clone());
        let project = projects.create(&owner, "Clanky").unwrap();
        a.remember(&UserScope::of(&owner), Scope::Private, "Likes tea")
            .unwrap();
        a.remember(
            &UserScope::in_project(&owner, &project),
            Scope::Project(project.id),
            "Use feat/",
        )
        .unwrap();
        a.record_setting("preferences", "size", &serde_json::json!(120));
        push_all(&hub, &desktop, &a);

        let b = SqliteStore::in_memory().unwrap();
        pull_all(&hub, &laptop, &b, 0);
        assert_eq!(b.recall(&UserScope::of(&owner), "tea", 5).len(), 1);
        assert!(ProjectStore::get(&b, project.id).is_some());
        assert_eq!(b.shared_settings().len(), 1);

        let t = SqliteStore::in_memory().unwrap();
        pull_all(&hub, &tablet, &t, 0);
        assert!(t.recall(&UserScope::of(&kid), "tea", 5).is_empty());
        assert!(ProjectStore::get(&t, project.id).is_none());
        assert_eq!(t.shared_settings().len(), 1, "settings are the household's");

        // The kid can't write into the owner's project or change settings.
        let k = SqliteStore::in_memory().unwrap();
        k.record_setting("preferences", "size", &serde_json::json!(75));
        let (accepted, refused) = hub
            .push(
                &tablet,
                &k.outbox()
                    .iter()
                    .map(|l| l.change.clone())
                    .collect::<Vec<_>>(),
            )
            .unwrap();
        assert_eq!((accepted, refused), (0, 1));
    }

    #[test]
    fn a_pull_waits_for_news() {
        let hub =
            Arc::new(Hub::in_memory("Home", Arc::new(SqliteStore::in_memory().unwrap())).unwrap());
        let owner = person("owner", Role::Owner);
        let desktop = paired(&hub, &owner, "Desktop");
        let laptop = paired(&hub, &owner, "Laptop");
        let waiting = {
            let (hub, laptop) = (hub.clone(), laptop.clone());
            std::thread::spawn(move || hub.pull(&laptop, 0, Duration::from_secs(5)))
        };
        std::thread::sleep(Duration::from_millis(100));
        let a = SqliteStore::in_memory().unwrap();
        a.record_setting("agent", "persona", &serde_json::json!("A butler"));
        push_all(&hub, &desktop, &a);
        let pulled = waiting.join().unwrap();
        assert_eq!(pulled.changes.len(), 1);
    }
}
