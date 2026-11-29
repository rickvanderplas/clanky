//! What devices and the hub send each other. Every request but pairing carries the
//! device token as `Authorization: Bearer <token>`.
//!
//! | Request | Body | Answer |
//! |---|---|---|
//! | `POST /pair` | [`PairRequest`] | [`PairResponse`] |
//! | `POST /sync/push` | [`PushRequest`] | [`PushResponse`] |
//! | `GET /sync/pull?after=<seq>&wait=<secs>` | | [`PullResponse`] |
//! | `POST /pairing-codes` | | [`PairingCode`] |
//! | `GET /devices` | | `[`[`DeviceInfo`]`]` |
//! | `POST /devices/rename` | [`RenameRequest`] | |
//! | `DELETE /devices/<id>` | | |
//! | `GET /status` | | [`ServerStatus`] |
//!
//! Errors come back with a 4xx or 5xx status and an [`ErrorBody`].

use clanky_agent::sync::Change;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairRequest {
    pub code: String,
    pub device_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairResponse {
    pub device_id: String,
    /// Shown once; the hub keeps only its hash.
    pub token: String,
    pub server_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PushRequest {
    pub changes: Vec<Change>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PushResponse {
    /// Changes the hub took; the rest were older than what it had, or not allowed.
    pub accepted: usize,
    pub refused: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Sequenced {
    pub seq: i64,
    pub change: Change,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PullResponse {
    pub changes: Vec<Sequenced>,
    /// Pull after this next time. Higher than the last change when the hub skipped
    /// changes this device may not see.
    pub seq: i64,
    /// More changes are waiting; pull again right away.
    pub more: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairingCode {
    /// One-time code like `K7Q4-9MZD`.
    pub code: String,
    /// Unix seconds.
    pub expires: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    /// Unix seconds of the last request, 0 when never seen.
    pub last_seen: u64,
    pub this_device: bool,
}

/// Renames the calling device.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenameRequest {
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerStatus {
    pub server_name: String,
    pub seq: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ErrorBody {
    pub error: String,
}
