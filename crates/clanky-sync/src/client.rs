//! What a device runs: push its outbox to the hub, pull what is new, apply it.

use crate::protocol::{
    DeviceInfo, ErrorBody, PairRequest, PairResponse, PairingCode, PullResponse, PushRequest,
    PushResponse, RenameRequest, ServerStatus,
};
use clanky_agent::sync::Change;
use clanky_agent::SqliteStore;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

/// The last hub sequence number this device has applied, in the store's meta table.
const SEQ_KEY: &str = "hub_seq";
/// At most this many changes per push.
const PUSH_BATCH: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientError {
    /// The address is not `https://`, or `http://` to this machine or a private network.
    Address(String),
    /// The hub could not be reached.
    Offline(String),
    /// The hub refused the token: the device was revoked or never paired.
    Unauthorized,
    /// The hub answered with an error.
    Server(String),
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Address(why) => f.write_str(why),
            Self::Offline(why) => write!(f, "can't reach the server: {why}"),
            Self::Unauthorized => f.write_str("this device is no longer paired with the server"),
            Self::Server(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for ClientError {}

/// What one round of sync did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SyncReport {
    pub pushed: usize,
    pub pulled: usize,
    /// Changes from elsewhere that changed something here.
    pub applied: usize,
    /// Changes of tables the caller handles itself (settings), applied or not.
    pub received: Vec<Change>,
}

/// Checks a server address. HTTPS always; plain HTTP only to this machine or a private
/// network (home LAN, Tailscale), where the network itself is trusted or encrypted.
pub fn check_address(address: &str) -> Result<String, ClientError> {
    let address = address.trim().trim_end_matches('/');
    let (scheme, rest) = address
        .split_once("://")
        .ok_or_else(|| ClientError::Address("the address needs https://".into()))?;
    let host = rest.split(['/', ':']).next().unwrap_or_default();
    if host.is_empty() {
        return Err(ClientError::Address("the address has no host".into()));
    }
    match scheme {
        "https" => Ok(address.to_string()),
        "http" if is_private(host) => Ok(address.to_string()),
        "http" => Err(ClientError::Address(
            "use https://, or http:// only on this computer or your own network".into(),
        )),
        _ => Err(ClientError::Address("the address needs https://".into())),
    }
}

fn is_private(host: &str) -> bool {
    if host == "localhost" || host.ends_with(".local") || host.ends_with(".ts.net") {
        return true;
    }
    match host.trim_matches(['[', ']']).parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => {
            let [a, b, ..] = ip.octets();
            ip.is_loopback() || ip.is_private() || (a == 100 && (64..128).contains(&b))
        }
        Ok(IpAddr::V6(ip)) => ip.is_loopback() || (ip.segments()[0] & 0xfe00) == 0xfc00,
        Err(_) => false,
    }
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(60))
        .build()
}

fn fail(e: ureq::Error) -> ClientError {
    match e {
        ureq::Error::Status(401, _) => ClientError::Unauthorized,
        ureq::Error::Status(code, response) => {
            let why = response
                .into_string()
                .ok()
                .and_then(|t| serde_json::from_str::<ErrorBody>(&t).ok())
                .map(|b| b.error)
                .ok_or(())
                .unwrap_or_else(|_| format!("the server answered {code}"));
            ClientError::Server(why)
        }
        ureq::Error::Transport(t) => ClientError::Offline(t.to_string()),
    }
}

fn read<T: serde::de::DeserializeOwned>(r: ureq::Response) -> Result<T, ClientError> {
    let text = r
        .into_string()
        .map_err(|e| ClientError::Offline(e.to_string()))?;
    serde_json::from_str(&text).map_err(|e| ClientError::Server(format!("unexpected answer: {e}")))
}

/// Pairs this device with a hub using a one-time code.
pub fn pair(address: &str, code: &str, device_name: &str) -> Result<PairResponse, ClientError> {
    let base = check_address(address)?;
    let body = PairRequest {
        code: code.to_string(),
        device_name: device_name.to_string(),
    };
    agent()
        .post(&format!("{base}/pair"))
        .set("Content-Type", "application/json")
        .send_string(&serde_json::to_string(&body).unwrap_or_default())
        .map_err(fail)
        .and_then(read)
}

/// A paired device's connection to its hub.
pub struct Client {
    base: String,
    token: String,
    store: Arc<SqliteStore>,
    http: ureq::Agent,
}

impl Client {
    pub fn new(address: &str, token: &str, store: Arc<SqliteStore>) -> Result<Self, ClientError> {
        Ok(Self {
            base: check_address(address)?,
            token: token.to_string(),
            store,
            http: agent(),
        })
    }

    fn get(&self, path: &str) -> ureq::Request {
        self.http
            .get(&format!("{}{path}", self.base))
            .set("Authorization", &format!("Bearer {}", self.token))
    }

    fn post(&self, path: &str) -> ureq::Request {
        self.http
            .post(&format!("{}{path}", self.base))
            .set("Authorization", &format!("Bearer {}", self.token))
    }

    pub fn status(&self) -> Result<ServerStatus, ClientError> {
        self.get("/status").call().map_err(fail).and_then(read)
    }

    pub fn devices(&self) -> Result<Vec<DeviceInfo>, ClientError> {
        self.get("/devices").call().map_err(fail).and_then(read)
    }

    pub fn create_code(&self) -> Result<PairingCode, ClientError> {
        self.post("/pairing-codes")
            .call()
            .map_err(fail)
            .and_then(read)
    }

    pub fn rename(&self, name: &str) -> Result<(), ClientError> {
        let body = RenameRequest {
            name: name.to_string(),
        };
        self.post("/devices/rename")
            .set("Content-Type", "application/json")
            .send_string(&serde_json::to_string(&body).unwrap_or_default())
            .map(|_| ())
            .map_err(fail)
    }

    pub fn revoke(&self, device: &str) -> Result<(), ClientError> {
        self.http
            .delete(&format!("{}/devices/{device}", self.base))
            .set("Authorization", &format!("Bearer {}", self.token))
            .call()
            .map(|_| ())
            .map_err(fail)
    }

    /// The last hub sequence number applied here.
    pub fn seq(&self) -> i64 {
        self.store
            .meta(SEQ_KEY)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0)
    }

    /// Pushes the outbox, then pulls until up to date. With `wait`, the first pull
    /// waits that long for news when there is nothing to push or pull.
    pub fn sync(&self, wait: Duration) -> Result<SyncReport, ClientError> {
        let mut report = SyncReport::default();
        loop {
            let outbox = self.store.outbox();
            if outbox.is_empty() {
                break;
            }
            let batch: Vec<_> = outbox.into_iter().take(PUSH_BATCH).collect();
            let body = PushRequest {
                changes: batch.iter().map(|l| l.change.clone()).collect(),
            };
            let _: PushResponse = self
                .post("/sync/push")
                .set("Content-Type", "application/json")
                .send_string(&serde_json::to_string(&body).unwrap_or_default())
                .map_err(fail)
                .and_then(read)?;
            report.pushed += batch.len();
            if let Some(last) = batch.last() {
                self.store.mark_pushed(last.seq);
            }
        }
        let mut wait = if report.pushed > 0 {
            Duration::ZERO
        } else {
            wait
        };
        loop {
            let after = self.seq();
            let pulled: PullResponse = self
                .get(&format!("/sync/pull?after={after}&wait={}", wait.as_secs()))
                .call()
                .map_err(fail)
                .and_then(read)?;
            for s in &pulled.changes {
                if s.change.table == clanky_agent::sync::table::SETTINGS {
                    report.received.push(s.change.clone());
                }
                if self.store.apply(&s.change).unwrap_or(false) {
                    report.applied += 1;
                }
            }
            report.pulled += pulled.changes.len();
            self.store.set_meta(SEQ_KEY, &pulled.seq.to_string());
            if !pulled.more {
                break;
            }
            wait = Duration::ZERO;
        }
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_need_https_outside_private_networks() {
        assert!(check_address("https://clanky.example.com/").is_ok());
        assert!(check_address("http://localhost:7457").is_ok());
        assert!(check_address("http://192.168.1.20:7457").is_ok());
        assert!(check_address("http://100.101.1.2:7457").is_ok());
        assert!(check_address("http://home.tailnet-1234.ts.net").is_ok());
        assert!(check_address("http://clanky.example.com").is_err());
        assert!(check_address("clanky.example.com").is_err());
        assert!(check_address("ftp://10.0.0.1").is_err());
        assert_eq!(
            check_address("https://a.example/").unwrap(),
            "https://a.example"
        );
    }
}
