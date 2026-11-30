//! Clanky's GitHub account (ADR 0002): sign in with the Clanky GitHub App through the
//! device flow, or with a fine-grained token as a stopgap. The token lives in the OS
//! keychain and is used by Clanky itself to clone repositories, push the branches it made
//! and open pull requests. It is never handed to a model or a coding agent.
//!
//! Settings (`github.json`): `client_id` and `app_slug` override the built-in Clanky GitHub
//! App. The environment variables `CLANKY_GITHUB_CLIENT_ID` and `CLANKY_GITHUB_APP_SLUG`
//! override both.

pub mod api;
pub mod git;

use api::{Client, Poll, PullRequest, Repo};
use clanky_agent::{Keychain, SecretStore};
use clanky_core::{Context, Module, ModuleError};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The Clanky GitHub App's client ID. Public by design: the device flow needs no secret.
pub const CLIENT_ID: Option<&str> = match option_env!("CLANKY_GITHUB_CLIENT_ID") {
    Some(id) => Some(id),
    None => Some("Iv23liOTpDo2dqCbuFBM"),
};
/// The app's name in its github.com/apps/... address, for the install page.
pub const APP_SLUG: Option<&str> = option_env!("CLANKY_GITHUB_APP_SLUG");

/// Keychain entry holding the signed-in [`Stored`] account.
const SECRET: &str = "github";

#[derive(Serialize, Deserialize)]
struct Stored {
    token: String,
    login: String,
    /// `app` (device flow) or `token` (pasted).
    via: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Account {
    pub login: String,
    /// `app` or `token`.
    pub via: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SignIn {
    pub user_code: String,
    pub verification_uri: String,
    /// Seconds until the code expires.
    pub expires_in: u64,
}

/// Everything the GitHub group in the Connections section shows.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct GitHubView {
    /// A GitHub App is set up, so "Sign in with GitHub" works.
    pub app_ready: bool,
    pub account: Option<Account>,
    /// A device-flow sign-in waiting for the person.
    pub sign_in: Option<SignIn>,
    /// Why the last sign-in failed.
    pub error: Option<String>,
    /// Where to choose the repositories the app can reach.
    pub install_url: Option<String>,
}

struct Pending {
    code: api::DeviceCode,
    started: Instant,
}

#[derive(Default)]
struct Flow {
    pending: Option<Pending>,
    error: Option<String>,
    /// Bumped on every start and cancel, so an old poller stops.
    generation: u64,
}

#[derive(Clone)]
pub struct GitHubService {
    secrets: Arc<dyn SecretStore>,
    client_id: Option<String>,
    app_slug: Option<String>,
    flow: Arc<Mutex<Flow>>,
}

fn non_empty(s: Option<String>) -> Option<String> {
    s.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

impl GitHubService {
    pub fn new(
        secrets: Arc<dyn SecretStore>,
        client_id: Option<String>,
        app_slug: Option<String>,
    ) -> Self {
        Self {
            secrets,
            client_id: non_empty(client_id),
            app_slug: non_empty(app_slug),
            flow: Arc::default(),
        }
    }

    fn stored(&self) -> Option<Stored> {
        serde_json::from_str(&self.secrets.get(SECRET)?).ok()
    }

    /// The signed-in token, for Clanky's own git and API calls.
    pub fn token(&self) -> Option<String> {
        self.stored().map(|s| s.token)
    }

    pub fn client(&self) -> Client {
        Client::new(self.token())
    }

    pub fn view(&self) -> GitHubView {
        let flow = self.flow.lock().unwrap();
        GitHubView {
            app_ready: self.client_id.is_some(),
            account: self.stored().map(|s| Account {
                login: s.login,
                via: s.via,
            }),
            sign_in: flow.pending.as_ref().map(|p| SignIn {
                user_code: p.code.user_code.clone(),
                verification_uri: p.code.verification_uri.clone(),
                expires_in: p
                    .code
                    .expires_in
                    .saturating_sub(p.started.elapsed().as_secs()),
            }),
            error: flow.error.clone(),
            install_url: Some(match &self.app_slug {
                Some(s) => format!("https://github.com/apps/{s}/installations/new"),
                None => "https://github.com/settings/installations".into(),
            }),
        }
    }

    /// Starts the device flow and polls GitHub in the background until the person approves,
    /// cancels or the code expires.
    pub fn start_sign_in(&self) -> Result<GitHubView, String> {
        let client_id = self
            .client_id
            .clone()
            .ok_or("This build has no GitHub App set up yet. Use a token for now.")?;
        let code = api::request_device_code(&client_id)?;
        let generation = {
            let mut flow = self.flow.lock().unwrap();
            flow.generation += 1;
            flow.error = None;
            flow.pending = Some(Pending {
                code: code.clone(),
                started: Instant::now(),
            });
            flow.generation
        };
        let me = self.clone();
        std::thread::Builder::new()
            .name("clanky-github-sign-in".into())
            .spawn(move || me.poll(&client_id, code, generation))
            .map_err(|e| e.to_string())?;
        Ok(self.view())
    }

    fn poll(&self, client_id: &str, code: api::DeviceCode, generation: u64) {
        let deadline = Instant::now() + Duration::from_secs(code.expires_in);
        let mut interval = code.interval.max(1);
        let outcome = loop {
            std::thread::sleep(Duration::from_secs(interval));
            if self.flow.lock().unwrap().generation != generation {
                return;
            }
            if Instant::now() > deadline {
                break Err("The code expired. Sign in again for a new one.".to_string());
            }
            match api::poll_device_code(client_id, &code.device_code) {
                Ok(Poll::Pending) => {}
                Ok(Poll::SlowDown) => interval += 5,
                Ok(Poll::Token(token)) => break self.save(&token, "app"),
                Ok(Poll::Failed(why)) => break Err(why),
                // A network hiccup: keep trying until the code expires.
                Err(_) => {}
            }
        };
        let mut flow = self.flow.lock().unwrap();
        if flow.generation == generation {
            flow.pending = None;
            flow.error = outcome.err();
        }
    }

    /// Checks the token with GitHub and stores it with its account name.
    fn save(&self, token: &str, via: &str) -> Result<(), String> {
        let user = Client::new(Some(token.to_string())).user()?;
        let stored = Stored {
            token: token.to_string(),
            login: user.login,
            via: via.to_string(),
        };
        self.secrets.set(
            SECRET,
            Some(&serde_json::to_string(&stored).map_err(|e| e.to_string())?),
        )
    }

    pub fn cancel_sign_in(&self) -> GitHubView {
        {
            let mut flow = self.flow.lock().unwrap();
            flow.generation += 1;
            flow.pending = None;
            flow.error = None;
        }
        self.view()
    }

    /// Signs in with a pasted personal access token.
    pub fn set_token(&self, token: &str) -> Result<GitHubView, String> {
        let token = token.trim();
        if token.is_empty() {
            return Err("Paste a token first.".into());
        }
        self.save(token, "token")?;
        self.cancel_sign_in();
        Ok(self.view())
    }

    /// Forgets the token on this device.
    pub fn sign_out(&self) -> Result<GitHubView, String> {
        self.secrets.set(SECRET, None)?;
        Ok(self.cancel_sign_in())
    }

    /// Looks up `owner/name` (or a GitHub address).
    pub fn repo(&self, spec: &str) -> Result<(String, Repo), String> {
        let (owner, name) = git::parse_repo(spec)
            .ok_or("Type a GitHub repository as owner/name, or paste its address.")?;
        let repo = self.client().repo(&owner, &name)?;
        Ok((owner, repo))
    }

    /// Clones a GitHub repository into `dest`, unless `dest` already is a checkout of it.
    pub fn clone_repo(&self, owner: &str, name: &str, dest: &Path) -> Result<(), String> {
        if dest.join(".git").exists() {
            return match git::origin_repo(dest) {
                Some((o, n)) if o.eq_ignore_ascii_case(owner) && n.eq_ignore_ascii_case(name) => {
                    Ok(())
                }
                _ => Err(format!(
                    "{} already holds another repository.",
                    dest.display()
                )),
            };
        }
        if dest.exists()
            && std::fs::read_dir(dest)
                .map(|mut d| d.next().is_some())
                .unwrap_or(true)
        {
            return Err(format!(
                "{} already exists and is not empty.",
                dest.display()
            ));
        }
        git::clone(self.token().as_deref(), owner, name, dest)
    }

    /// Pushes `branch` of the checkout at `repo` and opens a pull request for it against the
    /// repository's default branch.
    pub fn open_pull_request(
        &self,
        repo: &Path,
        branch: &str,
        title: &str,
        body: &str,
    ) -> Result<PullRequest, String> {
        let token = self
            .token()
            .ok_or("Sign in to GitHub first, in Settings under Connections.")?;
        let (owner, name) =
            git::origin_repo(repo).ok_or("This repository's origin is not on GitHub.")?;
        let client = Client::new(Some(token.clone()));
        let info = client.repo(&owner, &name)?;
        git::push(Some(&token), repo, branch)?;
        client.open_pull(&owner, &name, branch, &info.default_branch, title, body)
    }
}

pub struct GitHubModule {
    secrets: Arc<dyn SecretStore>,
}

impl GitHubModule {
    /// Keeps the GitHub token in the OS keychain.
    pub fn new() -> Self {
        Self::with_secrets(Arc::new(Keychain))
    }

    pub fn with_secrets(secrets: Arc<dyn SecretStore>) -> Self {
        Self { secrets }
    }
}

impl Default for GitHubModule {
    fn default() -> Self {
        Self::new()
    }
}

impl Module for GitHubModule {
    fn id(&self) -> &'static str {
        "github"
    }

    fn name(&self) -> &'static str {
        "GitHub"
    }

    fn setup(&mut self, ctx: &Context) -> Result<(), ModuleError> {
        let pick = |env: &str, key: &str, built_in: Option<&str>| {
            non_empty(std::env::var(env).ok())
                .or_else(|| non_empty(Some(ctx.settings.get(key, String::new()))))
                .or(built_in.map(str::to_string))
        };
        let service = GitHubService::new(
            self.secrets.clone(),
            pick("CLANKY_GITHUB_CLIENT_ID", "client_id", CLIENT_ID),
            pick("CLANKY_GITHUB_APP_SLUG", "app_slug", APP_SLUG),
        );
        ctx.provide(Arc::new(service))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clanky_agent::MemorySecrets;

    fn service(client_id: Option<&str>) -> GitHubService {
        GitHubService::new(
            Arc::new(MemorySecrets::default()),
            client_id.map(Into::into),
            Some("clanky".into()),
        )
    }

    #[test]
    fn view_without_app_or_account() {
        let s = service(None);
        let v = s.view();
        assert!(!v.app_ready);
        assert_eq!(v.account, None);
        assert_eq!(
            v.install_url.as_deref(),
            Some("https://github.com/apps/clanky/installations/new")
        );
        assert!(s.start_sign_in().unwrap_err().contains("token"));
    }

    #[test]
    fn reads_stored_account() {
        let secrets = Arc::new(MemorySecrets::default());
        secrets
            .set(SECRET, Some(r#"{"token":"t","login":"octo","via":"app"}"#))
            .unwrap();
        let s = GitHubService::new(secrets, Some(" ".into()), None);
        assert!(!s.view().app_ready, "a blank client id is no app");
        assert_eq!(
            s.view().account,
            Some(Account {
                login: "octo".into(),
                via: "app".into()
            })
        );
        assert_eq!(s.token().as_deref(), Some("t"));
        s.sign_out().unwrap();
        assert_eq!(s.token(), None);
    }

    #[test]
    fn empty_token_is_refused() {
        assert!(service(Some("Iv1")).set_token("  ").is_err());
    }

    #[test]
    fn rejects_bad_repository_names_before_the_network() {
        assert!(service(None).repo("not a repo").is_err());
    }
}
