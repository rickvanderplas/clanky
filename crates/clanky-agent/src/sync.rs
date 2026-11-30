//! Building blocks for sync across devices (ADR 0004): ids that can be made offline,
//! a hybrid logical clock, and the change records every synced write leaves behind.
//!
//! A store records a [`Change`] for each write to a synced table. A device pushes the
//! changes it made and applies the ones it pulls; the clock decides which write wins
//! when two devices changed the same record.

use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::fmt;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// A new record id: a random positive 53-bit integer, so devices can make ids offline
/// without clashing. 53 bits is what a JavaScript number holds exactly, so ids survive
/// the trip through the UI; it also fits SQLite's `INTEGER`.
pub fn new_id() -> u64 {
    let mut buf = [0u8; 8];
    if getrandom::getrandom(&mut buf).is_err() {
        // No OS randomness: fall back to the clock, still unique on this device.
        buf = now_ms().to_le_bytes();
    }
    let id = u64::from_le_bytes(buf) >> 11;
    id.max(1)
}

/// The record id of a shared setting: a stable 53-bit hash of `namespace/key` (FNV-1a),
/// so every device gives the same setting the same id.
pub fn setting_record(namespace: &str, key: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in namespace.bytes().chain(*b"/").chain(key.bytes()) {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    (hash >> 11).max(1)
}

/// A device id: 16 random bytes as hex.
pub fn new_device_id() -> String {
    let mut buf = [0u8; 16];
    let _ = getrandom::getrandom(&mut buf);
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// A point in hybrid logical time: wall clock milliseconds, a counter for events within
/// the same millisecond, and the device as a tie breaker. Ordered by those three.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    pub ms: u64,
    pub counter: u32,
    pub device: String,
}

impl Ord for Stamp {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.ms, self.counter, &self.device).cmp(&(other.ms, other.counter, &other.device))
    }
}

impl PartialOrd for Stamp {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for Stamp {
    /// Sorts the same as the stamp itself, so it can be compared as text in SQL.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:015}-{:08}-{}", self.ms, self.counter, self.device)
    }
}

impl Stamp {
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.splitn(3, '-');
        Some(Self {
            ms: parts.next()?.parse().ok()?,
            counter: parts.next()?.parse().ok()?,
            device: parts.next()?.to_string(),
        })
    }
}

/// The hybrid logical clock of one device. Never goes backwards, also when the wall
/// clock does, and moves past every stamp it has seen from other devices.
pub struct Clock {
    device: String,
    last: Mutex<(u64, u32)>,
}

impl Clock {
    pub fn new(device: impl Into<String>) -> Self {
        Self {
            device: device.into(),
            last: Mutex::new((0, 0)),
        }
    }

    pub fn device(&self) -> &str {
        &self.device
    }

    /// A stamp for a change made on this device now.
    pub fn tick(&self) -> Stamp {
        let mut last = self.last.lock().unwrap();
        let now = now_ms();
        *last = if now > last.0 {
            (now, 0)
        } else {
            (last.0, last.1 + 1)
        };
        Stamp {
            ms: last.0,
            counter: last.1,
            device: self.device.clone(),
        }
    }

    /// Moves the clock past a stamp received from another device.
    pub fn observe(&self, seen: &Stamp) {
        let mut last = self.last.lock().unwrap();
        if (seen.ms, seen.counter) > *last {
            *last = (seen.ms, seen.counter);
        }
    }
}

/// What a change does to its record.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    /// Create or replace the record with the payload.
    Put,
    /// Remove the record; it stays removed even if an older put arrives later.
    Delete,
}

impl Op {
    pub fn as_str(self) -> &'static str {
        match self {
            Op::Put => "put",
            Op::Delete => "delete",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "put" => Some(Op::Put),
            "delete" => Some(Op::Delete),
            _ => None,
        }
    }
}

/// The synced tables. Append-only data (artifact versions) gets its own table, so its
/// records never conflict.
pub mod table {
    pub const MEMORIES: &str = "memories";
    pub const PROJECTS: &str = "projects";
    pub const ARTIFACTS: &str = "artifacts";
    /// Record id is the artifact id; the payload carries the version number.
    pub const ARTIFACT_VERSIONS: &str = "artifact_versions";
    pub const THREADS: &str = "threads";
    /// Append only, like artifact versions.
    pub const THREAD_MESSAGES: &str = "thread_messages";
    pub const DECISIONS: &str = "decisions";
    /// Append only.
    pub const CHAT_LINES: &str = "chat_lines";
    /// Conversations from the chat bubble: title and times, private to their owner.
    pub const CHATS: &str = "chats";
    /// Append only; the messages of [`CHATS`].
    pub const CHAT_MESSAGES: &str = "chat_messages";

    /// Shared settings (ADR 0004 section 1); the record id comes from
    /// [`super::setting_record`].
    pub const SETTINGS: &str = "settings";

    /// Tables whose records are only ever added, so they never conflict.
    pub fn append_only(table: &str) -> bool {
        matches!(
            table,
            ARTIFACT_VERSIONS | THREAD_MESSAGES | CHAT_LINES | CHAT_MESSAGES
        )
    }
}

/// One write to a synced table.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub table: String,
    pub record: u64,
    pub op: Op,
    /// The whole record after the change; `null` for a delete.
    pub payload: serde_json::Value,
    pub stamp: Stamp,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_positive_and_differ() {
        let a = new_id();
        let b = new_id();
        assert!(a > 0 && b > 0 && a != b);
        assert!(a < 1 << 53);
    }

    #[test]
    fn clock_never_goes_back_and_passes_what_it_saw() {
        let clock = Clock::new("a");
        let first = clock.tick();
        let second = clock.tick();
        assert!(second > first);
        let future = Stamp {
            ms: first.ms + 60_000,
            counter: 3,
            device: "b".into(),
        };
        clock.observe(&future);
        let third = clock.tick();
        assert!(third > future);
    }

    #[test]
    fn stamp_text_sorts_like_the_stamp() {
        let a = Stamp {
            ms: 9,
            counter: 10,
            device: "x".into(),
        };
        let b = Stamp {
            ms: 10,
            counter: 0,
            device: "a".into(),
        };
        assert!(a < b);
        assert!(a.to_string() < b.to_string());
        assert_eq!(Stamp::parse(&b.to_string()), Some(b));
    }
}
