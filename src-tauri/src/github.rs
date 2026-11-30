//! Commands for the GitHub account (Settings, Connections), GitHub repositories as project
//! sources, and pull requests from the workspace. The logic lives in `clanky-github`.

use crate::AppState;
use clanky_agent::Source;
use clanky_code::{CodeService, TaskId};
use clanky_github::api::PullRequest;
use clanky_github::{GitHubService, GitHubView};
use std::sync::Arc;
use tauri::{AppHandle, State};

fn service<T: Send + Sync + 'static>(state: &State<AppState>) -> Result<Arc<T>, String> {
    state
        .kernel
        .lock()
        .unwrap()
        .services()
        .get::<T>()
        .ok_or_else(|| format!("service {} is not running", std::any::type_name::<T>()))
}

fn open_url(app: &AppHandle, url: &str) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn github_view(state: State<'_, AppState>) -> Result<GitHubView, String> {
    Ok(service::<GitHubService>(&state)?.view())
}

/// Starts the device flow: copies the code and opens GitHub's page to enter it.
#[tauri::command]
pub async fn github_sign_in(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<GitHubView, String> {
    let view = service::<GitHubService>(&state)?.start_sign_in()?;
    if let Some(s) = &view.sign_in {
        use tauri_plugin_clipboard_manager::ClipboardExt;
        let _ = app.clipboard().write_text(s.user_code.clone());
        open_url(&app, &s.verification_uri)?;
    }
    Ok(view)
}

#[tauri::command]
pub async fn github_cancel(state: State<'_, AppState>) -> Result<GitHubView, String> {
    Ok(service::<GitHubService>(&state)?.cancel_sign_in())
}

#[tauri::command]
pub async fn github_set_token(
    state: State<'_, AppState>,
    token: String,
) -> Result<GitHubView, String> {
    service::<GitHubService>(&state)?.set_token(&token)
}

#[tauri::command]
pub async fn github_sign_out(state: State<'_, AppState>) -> Result<GitHubView, String> {
    service::<GitHubService>(&state)?.sign_out()
}

/// Opens a github.com page, such as the device page, the app's install page or a pull request.
#[tauri::command]
pub fn github_open(app: AppHandle, url: String) -> Result<(), String> {
    if !url.starts_with("https://github.com/") {
        return Err("only github.com pages open from here".into());
    }
    open_url(&app, &url)
}

/// Clones a GitHub repository into `~/code/<name>` (or links the checkout already there)
/// and returns it as a repository source.
pub fn clone_source(state: &State<'_, AppState>, spec: &str) -> Result<Source, String> {
    let github = service::<GitHubService>(state)?;
    let (_, repo) = github.repo(spec)?;
    let (owner, name) = repo
        .full_name
        .split_once('/')
        .ok_or("unexpected repository name from GitHub")?;
    let dest = crate::projects::expand_home(&format!("~/code/{name}"));
    github.clone_repo(owner, name, &dest)?;
    Ok(Source::Repo {
        path: dest,
        remote: Some(format!("github.com/{}", repo.full_name)),
    })
}

/// Pushes an accepted task's branch and opens a pull request for it.
#[tauri::command]
pub async fn code_open_pr(state: State<'_, AppState>, task: TaskId) -> Result<PullRequest, String> {
    let who = crate::bridge::desktop_principal(&state)?;
    let code = service::<CodeService>(&state)?;
    let draft = code.pull_request_draft(&who, task)?;
    let pr = service::<GitHubService>(&state)?.open_pull_request(
        &draft.repo,
        &draft.branch,
        &draft.title,
        &draft.body,
    )?;
    code.set_pull_request(&who, task, &pr.html_url)?;
    Ok(pr)
}
