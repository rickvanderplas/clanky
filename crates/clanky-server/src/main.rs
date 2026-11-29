//! `clanky-server`: Clanky's own server, the hub that keeps every device in sync
//! (ADR 0004). It speaks the JSON protocol in `clanky_sync::protocol`.
//!
//! ```text
//! clanky-server [--data DIR] [--listen ADDR] [--name NAME]
//! clanky-server pair [--data DIR]        prints a one-time code to pair a device
//! ```
//!
//! It serves plain HTTP. Keep it on this machine or a private network (home LAN,
//! Tailscale), or put it behind an HTTPS proxy; devices refuse plain HTTP elsewhere.

use clanky_agent::{Assurance, Principal, Role, SqliteStore, UserId};
use clanky_sync::hub::{Device, Hub, HubError};
use clanky_sync::protocol::{
    ErrorBody, PairRequest, PushRequest, PushResponse, RenameRequest, ServerStatus,
};
use serde_json::json;
use std::io::Read;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tiny_http::{Header, Method, Request, Response, Server};

/// Longest a pull may wait for news.
const MAX_WAIT: Duration = Duration::from_secs(25);
/// Largest request body: a push batch with artifacts in it.
const MAX_BODY: u64 = 64 * 1024 * 1024;

struct Options {
    data: PathBuf,
    listen: String,
    name: String,
    pair: bool,
}

fn options() -> Result<Options, String> {
    let mut o = Options {
        data: PathBuf::from("clanky-data"),
        listen: "127.0.0.1:7457".into(),
        name: "Clanky server".into(),
        pair: false,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = |flag: &str| args.next().ok_or(format!("{flag} needs a value"));
        match arg.as_str() {
            "pair" => o.pair = true,
            "--data" => o.data = PathBuf::from(value("--data")?),
            "--listen" => o.listen = value("--listen")?,
            "--name" => o.name = value("--name")?,
            "-h" | "--help" => {
                return Err(
                    "usage: clanky-server [pair] [--data DIR] [--listen ADDR] [--name NAME]".into(),
                )
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(o)
}

/// The household owner; the only person who pairs devices from the command line.
fn owner() -> Principal {
    Principal {
        user: UserId::new("owner"),
        role: Role::Owner,
        assurance: Assurance::Verified,
        display_name: "Owner".into(),
    }
}

fn main() {
    let o = match options() {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    if let Err(e) = run(o) {
        eprintln!("clanky-server: {e}");
        std::process::exit(1);
    }
}

fn run(o: Options) -> Result<(), Box<dyn std::error::Error>> {
    std::fs::create_dir_all(&o.data)?;
    let data = Arc::new(SqliteStore::open(&o.data.join("clanky.db"))?);
    let hub = Arc::new(Hub::open(&o.name, data, &o.data.join("devices.db"))?);
    if o.pair {
        let code = hub.create_code(&owner())?;
        println!("Pairing code: {}", code.code);
        println!("It works once and expires in 10 minutes.");
        return Ok(());
    }
    let server = Server::http(&o.listen).map_err(|e| e.to_string())?;
    println!("{} listening on http://{}", o.name, o.listen);
    for request in server.incoming_requests() {
        let hub = hub.clone();
        std::thread::spawn(move || handle(&hub, request));
    }
    Ok(())
}

fn json_response<T: serde::Serialize>(status: u16, body: &T) -> Response<std::io::Cursor<Vec<u8>>> {
    let header = Header::from_bytes("Content-Type", "application/json").unwrap();
    Response::from_data(serde_json::to_vec(body).unwrap_or_default())
        .with_status_code(status)
        .with_header(header)
}

fn error(status: u16, message: &str) -> Response<std::io::Cursor<Vec<u8>>> {
    json_response(
        status,
        &ErrorBody {
            error: message.to_string(),
        },
    )
}

fn hub_error(e: HubError) -> Response<std::io::Cursor<Vec<u8>>> {
    let status = match e {
        HubError::Unauthorized => 401,
        HubError::BadCode => 403,
        HubError::NotFound => 404,
        HubError::BadRequest(_) => 400,
        HubError::Storage(_) => 500,
    };
    error(status, &e.to_string())
}

fn body<T: serde::de::DeserializeOwned>(request: &mut Request) -> Result<T, String> {
    let mut text = Vec::new();
    request
        .as_reader()
        .take(MAX_BODY)
        .read_to_end(&mut text)
        .map_err(|e| e.to_string())?;
    serde_json::from_slice(&text).map_err(|e| format!("bad request: {e}"))
}

fn device(hub: &Hub, request: &Request) -> Result<Device, HubError> {
    let token = request
        .headers()
        .iter()
        .find(|h| h.field.equiv("Authorization"))
        .and_then(|h| h.value.as_str().strip_prefix("Bearer "))
        .ok_or(HubError::Unauthorized)?;
    hub.authenticate(token.trim())
}

fn query(url: &str, key: &str) -> Option<String> {
    let (_, q) = url.split_once('?')?;
    q.split('&')
        .filter_map(|kv| kv.split_once('='))
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v.to_string())
}

fn handle(hub: &Hub, mut request: Request) {
    let url = request.url().to_string();
    let path = url.split('?').next().unwrap_or_default().to_string();
    let response = match (request.method().clone(), path.as_str()) {
        (Method::Post, "/pair") => match body::<PairRequest>(&mut request) {
            Ok(p) => hub
                .pair(&p.code, &p.device_name)
                .map(|r| json_response(200, &r))
                .unwrap_or_else(hub_error),
            Err(e) => error(400, &e),
        },
        (method, _) => match device(hub, &request) {
            Err(e) => hub_error(e),
            Ok(me) => match (method, path.as_str()) {
                (Method::Get, "/status") => json_response(
                    200,
                    &ServerStatus {
                        server_name: hub.name().to_string(),
                        seq: hub.seq(),
                    },
                ),
                (Method::Post, "/sync/push") => match body::<PushRequest>(&mut request) {
                    Ok(push) => hub
                        .push(&me, &push.changes)
                        .map(|(accepted, refused)| {
                            json_response(200, &PushResponse { accepted, refused })
                        })
                        .unwrap_or_else(hub_error),
                    Err(e) => error(400, &e),
                },
                (Method::Get, "/sync/pull") => {
                    let after = query(&url, "after")
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(0);
                    let wait = query(&url, "wait")
                        .and_then(|s| s.parse().ok())
                        .map(Duration::from_secs)
                        .unwrap_or_default()
                        .min(MAX_WAIT);
                    json_response(200, &hub.pull(&me, after, wait))
                }
                (Method::Post, "/pairing-codes") => {
                    if me.principal.role == Role::Owner {
                        hub.create_code(&me.principal)
                            .map(|c| json_response(200, &c))
                            .unwrap_or_else(hub_error)
                    } else {
                        error(403, "only the owner pairs new devices")
                    }
                }
                (Method::Post, "/devices/rename") => match body::<RenameRequest>(&mut request) {
                    Ok(r) => hub
                        .rename(&me, &r.name)
                        .map(|_| json_response(200, &json!({})))
                        .unwrap_or_else(hub_error),
                    Err(e) => error(400, &e),
                },
                (Method::Get, "/devices") => hub
                    .devices(&me)
                    .map(|d| json_response(200, &d))
                    .unwrap_or_else(hub_error),
                (Method::Delete, p) if p.starts_with("/devices/") => hub
                    .revoke(&me, &p["/devices/".len()..])
                    .map(|_| json_response(200, &json!({})))
                    .unwrap_or_else(hub_error),
                _ => error(404, "not found"),
            },
        },
    };
    let _ = request.respond(response);
}
