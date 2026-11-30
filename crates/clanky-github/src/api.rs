//! GitHub's REST API and the OAuth device flow, over plain HTTPS.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;

const API: &str = "https://api.github.com";
const DEVICE_CODE_URL: &str = "https://github.com/login/device/code";
const TOKEN_URL: &str = "https://github.com/login/oauth/access_token";
const USER_AGENT: &str = "clanky";

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(20))
        .user_agent(USER_AGENT)
        .build()
}

/// The first step of the device flow: what the person types on github.com.
#[derive(Debug, Clone, Deserialize)]
pub struct DeviceCode {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub expires_in: u64,
    #[serde(default = "default_interval")]
    pub interval: u64,
}

fn default_interval() -> u64 {
    5
}

/// One poll of the device flow.
#[derive(Debug, Clone, PartialEq)]
pub enum Poll {
    /// The person has not approved yet.
    Pending,
    /// Poll less often: add five seconds to the interval.
    SlowDown,
    Token(String),
    /// The flow ended without a token; the text says why.
    Failed(String),
}

pub fn request_device_code(client_id: &str) -> Result<DeviceCode, String> {
    let body = agent()
        .post(DEVICE_CODE_URL)
        .set("Accept", "application/json")
        .send_form(&[("client_id", client_id)])
        .map_err(|e| match e {
            ureq::Error::Status(401 | 404, _) => {
                "GitHub does not know this app's client ID.".to_string()
            }
            e => http_error(e),
        })?
        .into_json::<Value>()
        .map_err(|e| e.to_string())?;
    if let Some(err) = body.get("error").and_then(Value::as_str) {
        return Err(match err {
            "device_flow_disabled" => "Device flow is off for the Clanky GitHub App. Turn on Enable Device Flow in the app's settings.".into(),
            "unauthorized_client" | "incorrect_client_credentials" => "GitHub does not know this app's client ID.".into(),
            other => describe(&body, other),
        });
    }
    serde_json::from_value(body).map_err(|e| format!("unexpected answer from GitHub: {e}"))
}

pub fn poll_device_code(client_id: &str, device_code: &str) -> Result<Poll, String> {
    let body = agent()
        .post(TOKEN_URL)
        .set("Accept", "application/json")
        .send_form(&[
            ("client_id", client_id),
            ("device_code", device_code),
            ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
        ])
        .map_err(http_error)?
        .into_json::<Value>()
        .map_err(|e| e.to_string())?;
    Ok(read_poll(&body))
}

/// Reads the token endpoint's answer.
pub fn read_poll(body: &Value) -> Poll {
    if let Some(token) = body.get("access_token").and_then(Value::as_str) {
        return Poll::Token(token.to_string());
    }
    match body.get("error").and_then(Value::as_str) {
        Some("authorization_pending") => Poll::Pending,
        Some("slow_down") => Poll::SlowDown,
        Some("expired_token") => {
            Poll::Failed("The code expired. Sign in again for a new one.".into())
        }
        Some("access_denied") => Poll::Failed("Sign-in was cancelled on GitHub.".into()),
        Some(other) => Poll::Failed(describe(body, other)),
        None => Poll::Failed("GitHub sent no token.".into()),
    }
}

fn describe(body: &Value, code: &str) -> String {
    body.get("error_description")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| format!("GitHub said {code}."))
}

fn http_error(e: ureq::Error) -> String {
    match e {
        ureq::Error::Status(code, resp) => {
            let text = resp.into_string().unwrap_or_default();
            let message = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| v.get("message").and_then(Value::as_str).map(str::to_string));
            match (code, message) {
                (401, _) => "GitHub did not accept the token. Sign in again.".into(),
                (404, _) => "GitHub could not find it, or this account has no access. For a private repository, install the Clanky app on it.".into(),
                (_, Some(m)) => format!("GitHub said: {m} ({code})"),
                (_, None) => format!("GitHub answered {code}"),
            }
        }
        ureq::Error::Transport(t) => format!("Could not reach GitHub: {t}"),
    }
}

/// The signed-in account.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct User {
    pub login: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Repo {
    pub full_name: String,
    pub name: String,
    pub default_branch: String,
    pub private: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PullRequest {
    pub number: u64,
    pub html_url: String,
}

/// A REST client; without a token it reads public data only.
pub struct Client {
    token: Option<String>,
}

impl Client {
    pub fn new(token: Option<String>) -> Self {
        Self { token }
    }

    fn request(&self, method: &str, path: &str) -> ureq::Request {
        let mut req = agent()
            .request(method, &format!("{API}{path}"))
            .set("Accept", "application/vnd.github+json")
            .set("X-GitHub-Api-Version", "2022-11-28");
        if let Some(t) = &self.token {
            req = req.set("Authorization", &format!("Bearer {t}"));
        }
        req
    }

    fn get<T: for<'de> Deserialize<'de>>(&self, path: &str) -> Result<T, String> {
        self.request("GET", path)
            .call()
            .map_err(http_error)?
            .into_json()
            .map_err(|e| format!("unexpected answer from GitHub: {e}"))
    }

    pub fn user(&self) -> Result<User, String> {
        self.get("/user")
    }

    pub fn repo(&self, owner: &str, name: &str) -> Result<Repo, String> {
        self.get(&format!("/repos/{owner}/{name}"))
    }

    /// Opens a pull request, or returns the open one for `head` if there is one.
    pub fn open_pull(
        &self,
        owner: &str,
        name: &str,
        head: &str,
        base: &str,
        title: &str,
        body: &str,
    ) -> Result<PullRequest, String> {
        let created = self
            .request("POST", &format!("/repos/{owner}/{name}/pulls"))
            .send_json(json!({ "title": title, "head": head, "base": base, "body": body }));
        match created {
            Ok(resp) => resp
                .into_json()
                .map_err(|e| format!("unexpected answer from GitHub: {e}")),
            Err(ureq::Error::Status(422, resp)) => {
                let text = resp.into_string().unwrap_or_default();
                let open: Vec<PullRequest> = self
                    .get(&format!(
                        "/repos/{owner}/{name}/pulls?state=open&head={owner}:{head}"
                    ))
                    .unwrap_or_default();
                open.into_iter().next().ok_or_else(|| unprocessable(&text))
            }
            Err(e) => Err(http_error(e)),
        }
    }
}

fn unprocessable(text: &str) -> String {
    let v: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    let detail = v
        .get("errors")
        .and_then(Value::as_array)
        .and_then(|e| e.first())
        .and_then(|e| e.get("message"))
        .and_then(Value::as_str)
        .or_else(|| v.get("message").and_then(Value::as_str))
        .unwrap_or("the pull request could not be opened");
    format!("GitHub said: {detail}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_poll_answers() {
        assert_eq!(
            read_poll(&json!({"access_token": "ghu_x", "token_type": "bearer"})),
            Poll::Token("ghu_x".into())
        );
        assert_eq!(
            read_poll(&json!({"error": "authorization_pending"})),
            Poll::Pending
        );
        assert_eq!(
            read_poll(&json!({"error": "slow_down", "interval": 10})),
            Poll::SlowDown
        );
        assert!(matches!(
            read_poll(&json!({"error": "expired_token"})),
            Poll::Failed(_)
        ));
        assert!(matches!(
            read_poll(&json!({"error": "access_denied"})),
            Poll::Failed(_)
        ));
        assert_eq!(
            read_poll(&json!({"error": "x", "error_description": "Odd."})),
            Poll::Failed("Odd.".into())
        );
    }

    #[test]
    fn device_code_defaults_interval() {
        let code: DeviceCode = serde_json::from_value(json!({
            "device_code": "d", "user_code": "ABCD-1234",
            "verification_uri": "https://github.com/login/device", "expires_in": 899
        }))
        .unwrap();
        assert_eq!(code.interval, 5);
    }

    #[test]
    fn explains_unprocessable() {
        let text = r#"{"message":"Validation Failed","errors":[{"message":"No commits between main and feat/x"}]}"#;
        assert_eq!(
            unprocessable(text),
            "GitHub said: No commits between main and feat/x"
        );
        assert_eq!(unprocessable("{\"message\":\"Nope\"}"), "GitHub said: Nope");
    }
}
