//! The workspace's project commands: projects, project memory, sources, artifacts,
//! threads and the project chat (ADR 0003). The window itself is `workspace_window`. Every command acts as the local desktop user;
//! the services in `clanky-agent` check what that person may see and change.

use crate::AppState;
use clanky_agent::artifact::{Artifact, ArtifactFrom, ArtifactKind};
use clanky_agent::thread::{Answered, Author, Decision, Step, StepState, ThreadMessage};
use clanky_agent::{
    ArtifactId, ArtifactService, Directory, Memory, MemoryStore, Origin, Principal, Project,
    ProjectChat, ProjectChatLine, ProjectId, ProjectRole, ProjectService, ProjectUpdate, Scope,
    Source, Thread, ThreadId, ThreadManager, UserScope,
};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::UNIX_EPOCH;
use tauri::{AppHandle, Manager, State};

fn service<T: Send + Sync + 'static>(state: &State<AppState>) -> Result<Arc<T>, String> {
    state
        .kernel
        .lock()
        .unwrap()
        .services()
        .get::<T>()
        .ok_or_else(|| "projects are not available: the agent module is not running".into())
}

/// The person at this desktop.
fn me(state: &State<AppState>) -> Result<Principal, String> {
    Ok(service::<Directory>(state)?.resolve("desktop", None))
}

fn secs(t: std::time::SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

#[derive(Serialize)]
pub struct ProjectSummary {
    id: u64,
    name: String,
    archived: bool,
    /// e.g. "1 repository, 1 folder".
    meta: String,
}

#[derive(Serialize)]
pub struct SourceView {
    kind: &'static str,
    name: String,
    path: String,
}

#[derive(Serialize)]
pub struct MemoryView {
    id: u64,
    text: String,
    origin: Origin,
    created: u64,
}

#[derive(Serialize)]
pub struct ArtifactSummary {
    id: u64,
    title: String,
    kind: String,
    versions: u32,
    /// "artifact", "file" (a file Clanky or a thread wrote) or "upload".
    group: &'static str,
    /// Where it came from, e.g. "Made in Fix login".
    from: String,
}

fn group_of(a: &Artifact) -> &'static str {
    match (&a.kind, &a.from) {
        (_, ArtifactFrom::Upload) => "upload",
        (ArtifactKind::File { .. }, _) => "file",
        _ => "artifact",
    }
}

fn from_label(a: &Artifact, threads: &[Thread]) -> String {
    match &a.from {
        ArtifactFrom::Clanky => "Saved by Clanky".into(),
        ArtifactFrom::Upload => "Added by you".into(),
        ArtifactFrom::Thread { id } => threads
            .iter()
            .find(|t| t.id.0 == *id)
            .map(|t| format!("Made in {}", t.title))
            .unwrap_or_else(|| "Made in a thread".into()),
    }
}

#[derive(Serialize)]
pub struct ThreadSummary {
    id: u64,
    title: String,
    state: clanky_agent::ThreadState,
    runner: String,
    updated: u64,
    /// Checklist lines done, and in total; 0 of 0 when the thread keeps none.
    steps_done: usize,
    steps_total: usize,
}

#[derive(Serialize)]
pub struct ProjectView {
    id: u64,
    name: String,
    instructions: String,
    archived: bool,
    members: String,
    can_write: bool,
    can_manage: bool,
    sources: Vec<SourceView>,
    memory: Vec<MemoryView>,
    artifacts: Vec<ArtifactSummary>,
    threads: Vec<ThreadSummary>,
    decisions: Vec<DecisionView>,
    working: usize,
    queued: usize,
    limit: usize,
}

#[derive(Serialize)]
pub struct DecisionView {
    id: u64,
    /// `None` when Clanky asks in the project chat himself.
    thread: Option<u64>,
    thread_title: String,
    question: String,
    options: Vec<(String, String)>,
    recommended: usize,
    reason: String,
    /// Clanky waits on this mid-step: a yes for something he wants to do.
    waiting: bool,
    /// The exact thing asked about, such as a command; may be empty.
    detail: String,
}

fn meta(p: &Project) -> String {
    let count = |kind: &str| {
        p.sources
            .iter()
            .filter(|s| s.label().starts_with(kind))
            .count()
    };
    let parts: Vec<String> = [
        ("repo", "repository", "repositories"),
        ("folder", "folder", "folders"),
        ("file", "file", "files"),
        ("web", "web page", "web pages"),
    ]
    .iter()
    .filter_map(|(k, one, many)| match count(k) {
        0 => None,
        1 => Some(format!("1 {one}")),
        n => Some(format!("{n} {many}")),
    })
    .collect();
    if parts.is_empty() {
        "No sources yet".into()
    } else {
        parts.join(", ")
    }
}

fn kind_label(kind: &ArtifactKind) -> String {
    match kind {
        ArtifactKind::Html => "HTML".into(),
        ArtifactKind::Markdown => "Markdown".into(),
        ArtifactKind::Svg => "SVG".into(),
        ArtifactKind::Mermaid => "Mermaid".into(),
        ArtifactKind::Code { lang } => format!("Code ({lang})"),
        ArtifactKind::File { mime, .. } => match mime.split('/').next() {
            Some("image") => "Image".into(),
            Some("text") => "Text file".into(),
            _ if mime == "application/pdf" => "PDF".into(),
            _ if mime == "application/json" => "JSON".into(),
            _ => "File".into(),
        },
    }
}

fn runner_label(t: &Thread) -> String {
    match &t.runner {
        clanky_agent::Runner::Clanky => "Clanky".into(),
        clanky_agent::Runner::Coding { backend } => match backend.as_str() {
            "" => "Coding agent in a worktree".into(),
            "claude-code" => "Claude Code in a worktree".into(),
            "codex" => "Codex in a worktree".into(),
            "goose" => "goose in a worktree".into(),
            other => format!("{other} in a worktree"),
        },
    }
}

fn source_view(s: &Source) -> SourceView {
    let (kind, path) = match s {
        Source::Repo {
            path,
            remote: Some(remote),
        } if remote.starts_with("github.com/") => {
            return SourceView {
                kind: "GitHub repository",
                name: remote.trim_start_matches("github.com/").to_string(),
                path: path.display().to_string(),
            }
        }
        Source::Repo { path, .. } => ("Repository", path),
        Source::Folder { path } => ("Folder", path),
        Source::File { path } => ("File", path),
        Source::Web { url } => {
            return SourceView {
                kind: "Web page",
                name: url.clone(),
                path: url.clone(),
            }
        }
    };
    SourceView {
        kind,
        name: path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string()),
        path: path.display().to_string(),
    }
}

fn memory_view(m: Memory) -> MemoryView {
    MemoryView {
        id: m.id,
        text: m.text,
        origin: m.origin,
        created: secs(m.created),
    }
}

/// Projects live in the workspace; this opens it.
#[tauri::command]
pub async fn projects_open(app: AppHandle) -> Result<(), String> {
    crate::workspace_window::open(&app).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn projects_list(state: State<AppState>) -> Result<Vec<ProjectSummary>, String> {
    let who = me(&state)?;
    Ok(service::<ProjectService>(&state)?
        .list(&who, true)
        .iter()
        .map(|p| ProjectSummary {
            id: p.id.0,
            name: p.name.clone(),
            archived: p.archived,
            meta: meta(p),
        })
        .collect())
}

#[tauri::command]
pub fn project_create(state: State<AppState>, name: String) -> Result<u64, String> {
    let who = me(&state)?;
    service::<ProjectService>(&state)?
        .create(&who, &name)
        .map(|p| p.id.0)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn project_view(state: State<AppState>, id: u64) -> Result<ProjectView, String> {
    let who = me(&state)?;
    let id = ProjectId(id);
    let project = service::<ProjectService>(&state)?
        .get(&who, id)
        .map_err(|e| e.to_string())?;
    let role = project.role_of(&who);
    let directory = service::<Directory>(&state)?;
    let name_of = |u: &clanky_agent::UserId| {
        directory
            .user(u)
            .map(|u| u.display_name)
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| u.to_string())
    };
    let mut members = vec![format!("{}, owner", name_of(&project.owner))];
    for m in &project.members {
        let role = match m.role {
            ProjectRole::Owner => "owner",
            ProjectRole::Editor => "editor",
            ProjectRole::Viewer => "viewer",
        };
        members.push(format!("{}, {role}", name_of(&m.user)));
    }
    let memory = service::<Arc<dyn MemoryStore>>(&state)?
        .list(&UserScope::in_project(&who, &project), Scope::Project(id))
        .into_iter()
        .map(memory_view)
        .collect();
    let threads = service::<ThreadManager>(&state)?;
    let list = threads.list(&who, id);
    let artifacts = service::<ArtifactService>(&state)?
        .list(&who, Some(id))
        .into_iter()
        .map(|a| ArtifactSummary {
            id: a.id.0,
            kind: kind_label(&a.kind),
            versions: a.versions,
            group: group_of(&a),
            from: from_label(&a, &list),
            title: a.title,
        })
        .collect();
    let decisions = threads
        .open_decisions(&who, id)
        .into_iter()
        .map(|d: Decision| DecisionView {
            id: d.id,
            thread: d.thread.map(|t| t.0),
            thread_title: list
                .iter()
                .find(|t| Some(t.id) == d.thread)
                .map(|t| t.title.clone())
                .unwrap_or_default(),
            question: d.question,
            options: d
                .options
                .into_iter()
                .map(|o| (o.label, o.consequence))
                .collect(),
            recommended: d.recommended,
            reason: d.reason,
            waiting: d.waiting,
            detail: d.detail,
        })
        .collect();
    let (working, queued, limit) = threads.load(id);
    Ok(ProjectView {
        id: id.0,
        name: project.name.clone(),
        instructions: project.instructions.clone(),
        archived: project.archived,
        members: members.join(". "),
        can_write: role.is_some_and(ProjectRole::can_write),
        can_manage: role.is_some_and(ProjectRole::can_manage),
        sources: project.sources.iter().map(source_view).collect(),
        memory,
        artifacts,
        threads: list
            .iter()
            .map(|t| ThreadSummary {
                id: t.id.0,
                title: t.title.clone(),
                state: t.state,
                runner: runner_label(t),
                updated: t.updated,
                steps_done: t
                    .steps
                    .iter()
                    .filter(|s| s.state == StepState::Done)
                    .count(),
                steps_total: t.steps.len(),
            })
            .collect(),
        decisions,
        working,
        queued,
        limit,
    })
}

#[tauri::command]
pub fn project_update(
    state: State<AppState>,
    id: u64,
    name: Option<String>,
    description: Option<String>,
    instructions: Option<String>,
    archived: Option<bool>,
) -> Result<(), String> {
    let who = me(&state)?;
    service::<ProjectService>(&state)?
        .update(
            &who,
            ProjectId(id),
            ProjectUpdate {
                name,
                description,
                instructions,
                archived,
                include_household: None,
            },
        )
        .map_err(|e| e.to_string())?;
    // An archived project is read-only: nothing keeps running in it.
    if archived == Some(true) {
        if let Ok(threads) = service::<ThreadManager>(&state) {
            threads.stop_project(ProjectId(id));
        }
    }
    Ok(())
}

/// [`parse_source`], plus "github": `owner/name`, cloned into `~/code/<name>`.
fn source_from(state: &State<'_, AppState>, kind: &str, text: &str) -> Result<Source, String> {
    if kind == "github" {
        crate::github::clone_source(state, text)
    } else {
        parse_source(kind, text)
    }
}

/// A source from the settings form. `kind` is "repo", "folder", "file", "web", or
/// "local": a folder on this device, linked as a repository when it is a git checkout.
fn parse_source(kind: &str, text: &str) -> Result<Source, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("Type a location first.".into());
    }
    if kind == "web" {
        let lower = text.to_ascii_lowercase();
        if !(lower.starts_with("https://") || lower.starts_with("http://")) {
            return Err("A web address starts with https://".into());
        }
        return Ok(Source::Web { url: text.into() });
    }
    let path = expand_home(text);
    Ok(match kind {
        "local" if path.join(".git").exists() => Source::Repo { path, remote: None },
        "local" | "folder" => Source::Folder { path },
        "repo" => Source::Repo { path, remote: None },
        "file" => Source::File { path },
        other => return Err(format!("unknown source kind \"{other}\"")),
    })
}

/// `~/code/app` to a full path.
pub(crate) fn expand_home(text: &str) -> PathBuf {
    match text
        .strip_prefix("~/")
        .or(if text == "~" { Some("") } else { None })
    {
        Some(rest) => std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(|home| PathBuf::from(home).join(rest))
            .unwrap_or_else(|| PathBuf::from(text)),
        None => PathBuf::from(text),
    }
}

#[derive(Serialize)]
pub struct MemberView {
    id: String,
    name: String,
    /// "owner", "editor" or "viewer".
    role: &'static str,
    you: bool,
}

#[derive(Serialize)]
pub struct DeletePreview {
    memories: usize,
    artifacts: usize,
    versions: u32,
    threads: usize,
    running: usize,
}

#[derive(Serialize)]
pub struct ProjectSettings {
    id: u64,
    name: String,
    description: String,
    instructions: String,
    archived: bool,
    can_write: bool,
    can_manage: bool,
    sources: Vec<SourceView>,
    members: Vec<MemberView>,
    /// People who could be added: everyone in the household not in the project yet.
    candidates: Vec<MemberView>,
    delete: DeletePreview,
}

fn role_name(role: ProjectRole) -> &'static str {
    match role {
        ProjectRole::Owner => "owner",
        ProjectRole::Editor => "editor",
        ProjectRole::Viewer => "viewer",
    }
}

#[tauri::command]
pub fn project_settings(state: State<AppState>, id: u64) -> Result<ProjectSettings, String> {
    let who = me(&state)?;
    let id = ProjectId(id);
    let project = service::<ProjectService>(&state)?
        .get(&who, id)
        .map_err(|e| e.to_string())?;
    let role = project.role_of(&who);
    let directory = service::<Directory>(&state)?;
    let view = |user: &clanky_agent::UserId, role: ProjectRole| MemberView {
        id: user.to_string(),
        name: directory
            .user(user)
            .map(|u| u.display_name)
            .unwrap_or_else(|| user.to_string()),
        role: role_name(role),
        you: user == &who.user,
    };
    let mut members = vec![view(&project.owner, ProjectRole::Owner)];
    members.extend(project.members.iter().map(|m| view(&m.user, m.role)));
    let candidates = directory
        .users()
        .into_iter()
        .filter(|u| u.role != clanky_agent::Role::Guest)
        .filter(|u| !members.iter().any(|m| m.id == u.id.to_string()))
        .map(|u| view(&u.id, ProjectRole::Viewer))
        .collect();
    let memories = service::<Arc<dyn MemoryStore>>(&state)?
        .list(&UserScope::in_project(&who, &project), Scope::Project(id))
        .len();
    let artifacts = service::<ArtifactService>(&state)?.list(&who, Some(id));
    let threads = service::<ThreadManager>(&state)?;
    Ok(ProjectSettings {
        id: id.0,
        name: project.name.clone(),
        description: project.description.clone(),
        instructions: project.instructions.clone(),
        archived: project.archived,
        can_write: role.is_some_and(ProjectRole::can_write),
        can_manage: role.is_some_and(ProjectRole::can_manage),
        sources: project.sources.iter().map(source_view).collect(),
        members,
        candidates,
        delete: DeletePreview {
            memories,
            artifacts: artifacts.len(),
            versions: artifacts.iter().map(|a| a.versions).sum(),
            threads: threads.list(&who, id).len(),
            running: threads.running(id),
        },
    })
}

/// Puts a source at `index`: in place of the one there (`replace`), or before it, which
/// is how a removal is undone.
/// Async: a GitHub repository is cloned first.
#[tauri::command]
pub async fn project_put_source(
    state: State<'_, AppState>,
    id: u64,
    index: usize,
    kind: String,
    path: String,
    replace: bool,
) -> Result<(), String> {
    let who = me(&state)?;
    let source = source_from(&state, &kind, &path)?;
    service::<ProjectService>(&state)?
        .put_source(&who, ProjectId(id), index, source, replace)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// `role` is "editor" or "viewer"; none removes the member.
#[tauri::command]
pub fn project_set_member(
    state: State<AppState>,
    id: u64,
    user: String,
    role: Option<String>,
) -> Result<(), String> {
    let who = me(&state)?;
    let role = match role.as_deref() {
        None => None,
        Some("editor") => Some(ProjectRole::Editor),
        Some("viewer") => Some(ProjectRole::Viewer),
        Some(other) => return Err(format!("unknown role \"{other}\"")),
    };
    service::<ProjectService>(&state)?
        .set_member(&who, ProjectId(id), &clanky_agent::UserId::new(&user), role)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Deletes a project with its memory, artifacts, threads and chat. Linked repositories
/// and folders stay where they are. Only the project's owner may do this.
pub fn delete_project(
    state: &State<AppState>,
    who: &Principal,
    id: ProjectId,
) -> Result<(), String> {
    service::<ProjectService>(state)?
        .delete(who, id)
        .map_err(|e| e.to_string())?;
    if let Ok(threads) = service::<ThreadManager>(state) {
        threads.stop_project(id);
        threads.remove_project(id);
    }
    Ok(())
}

#[tauri::command]
pub fn project_delete(state: State<AppState>, id: u64) -> Result<(), String> {
    let who = me(&state)?;
    delete_project(&state, &who, ProjectId(id))
}

/// `kind` is "repo", "folder", "file", "local", "web" or "github": clones the repository into `~/code/<name>` first. Async: a clone takes a while.
#[tauri::command]
pub async fn project_add_source(
    state: State<'_, AppState>,
    id: u64,
    kind: String,
    path: String,
) -> Result<(), String> {
    let who = me(&state)?;
    let source = source_from(&state, &kind, &path)?;
    service::<ProjectService>(&state)?
        .add_source(&who, ProjectId(id), source)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn project_remove_source(state: State<AppState>, id: u64, index: usize) -> Result<(), String> {
    let who = me(&state)?;
    service::<ProjectService>(&state)?
        .remove_source(&who, ProjectId(id), index)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

fn project_scope(state: &State<AppState>, id: u64) -> Result<UserScope, String> {
    let who = me(state)?;
    let project = service::<ProjectService>(state)?
        .get(&who, ProjectId(id))
        .map_err(|e| e.to_string())?;
    Ok(UserScope::in_project(&who, &project))
}

#[tauri::command]
pub fn project_memory_edit(
    state: State<AppState>,
    id: u64,
    memory: u64,
    text: String,
) -> Result<(), String> {
    let scope = project_scope(&state, id)?;
    service::<Arc<dyn MemoryStore>>(&state)?
        .edit(&scope, memory, &text)
        .map(|_| ())
        .map_err(|e| e.0)
}

#[tauri::command]
pub fn project_memory_delete(state: State<AppState>, id: u64, memory: u64) -> Result<(), String> {
    let scope = project_scope(&state, id)?;
    service::<Arc<dyn MemoryStore>>(&state)?
        .forget(&scope, memory)
        .map(|_| ())
        .map_err(|e| e.0)
}

#[derive(Serialize)]
pub struct ArtifactView {
    id: u64,
    title: String,
    kind: String,
    /// "html", "markdown", "svg", "mermaid" or "code".
    render: &'static str,
    /// For files: the media type; binary content arrives as base64.
    mime: String,
    extension: String,
    version: u32,
    versions: u32,
    network: bool,
    can_write: bool,
    can_manage: bool,
    content: String,
}

#[tauri::command]
pub fn artifact_view(
    state: State<AppState>,
    id: u64,
    version: Option<u32>,
) -> Result<ArtifactView, String> {
    let who = me(&state)?;
    let (a, content) = service::<ArtifactService>(&state)?
        .read(&who, ArtifactId(id), version)
        .map_err(|e| e.to_string())?;
    let role = match a.project {
        Some(p) => service::<ProjectService>(&state)?
            .get(&who, p)
            .ok()
            .and_then(|p| p.role_of(&who)),
        None => Some(ProjectRole::Owner),
    };
    Ok(ArtifactView {
        id: a.id.0,
        title: a.title.clone(),
        kind: kind_label(&a.kind),
        render: match a.kind {
            ArtifactKind::Html => "html",
            ArtifactKind::Markdown => "markdown",
            ArtifactKind::Svg => "svg",
            ArtifactKind::Mermaid => "mermaid",
            ArtifactKind::Code { .. } => "code",
            ArtifactKind::File { binary: true, .. } => "binary",
            ArtifactKind::File { .. } => "text",
        },
        mime: match &a.kind {
            ArtifactKind::File { mime, .. } => mime.clone(),
            _ => String::new(),
        },
        extension: a.kind.extension().to_string(),
        version: version.unwrap_or(a.versions),
        versions: a.versions,
        network: a.network,
        can_write: role.is_some_and(ProjectRole::can_write),
        can_manage: role.is_some_and(ProjectRole::can_manage),
        content,
    })
}

#[tauri::command]
pub fn artifact_restore(state: State<AppState>, id: u64, version: u32) -> Result<u32, String> {
    let who = me(&state)?;
    service::<ArtifactService>(&state)?
        .restore(&who, ArtifactId(id), version)
        .map(|a| a.versions)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn artifact_set_network(state: State<AppState>, id: u64, on: bool) -> Result<(), String> {
    let who = me(&state)?;
    service::<ArtifactService>(&state)?
        .set_network(&who, ArtifactId(id), on)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Adds a file the person picked or dropped to the project library. `data` is base64.
#[tauri::command]
pub fn library_upload(
    state: State<AppState>,
    id: u64,
    name: String,
    data: String,
) -> Result<u64, String> {
    use base64::Engine;
    let who = me(&state)?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data.as_bytes())
        .map_err(|_| "the file could not be read".to_string())?;
    service::<ArtifactService>(&state)?
        .upload(&who, ProjectId(id), &name, &bytes)
        .map(|a| a.id.0)
        .map_err(|e| e.to_string())
}

#[derive(Serialize)]
pub struct ThreadLine {
    /// "you", "clanky" (a note from the project chat) or "thread".
    who: &'static str,
    text: String,
    /// Unix seconds; 0 when unknown.
    at: u64,
}

#[derive(Serialize)]
pub struct ThreadView {
    id: u64,
    title: String,
    state: clanky_agent::ThreadState,
    runner: String,
    updated: u64,
    history: Vec<ThreadLine>,
    steps: Vec<Step>,
}

#[tauri::command]
pub fn thread_view(state: State<AppState>, id: u64) -> Result<ThreadView, String> {
    let who = me(&state)?;
    let (t, messages) = service::<ThreadManager>(&state)?
        .read(&who, ThreadId(id))
        .map_err(|e| e.to_string())?;
    Ok(ThreadView {
        id: t.id.0,
        title: t.title.clone(),
        state: t.state,
        runner: runner_label(&t),
        updated: t.updated,
        history: messages
            .into_iter()
            .map(|m: ThreadMessage| ThreadLine {
                who: match m.author {
                    Author::Person(_) => "you",
                    Author::Orchestrator => "clanky",
                    Author::Thread => "thread",
                },
                text: m.text,
                at: m.at,
            })
            .collect(),
        steps: t.steps,
    })
}

#[tauri::command]
pub fn thread_rename(state: State<AppState>, id: u64, title: String) -> Result<(), String> {
    let who = me(&state)?;
    service::<ThreadManager>(&state)?
        .rename(&who, ThreadId(id), &title)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Stop, or resume/reopen by sending a message.
#[tauri::command]
pub fn thread_stop(state: State<AppState>, id: u64) -> Result<(), String> {
    let who = me(&state)?;
    service::<ThreadManager>(&state)?
        .stop(&who, ThreadId(id))
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn thread_send(state: State<AppState>, id: u64, text: String) -> Result<(), String> {
    let who = me(&state)?;
    service::<ThreadManager>(&state)?
        .message(&who, ThreadId(id), &text, true)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// The person's answer to a decision card. An answer to Clanky's own question goes to
/// the project chat as the person's message; his turn runs in the background.
#[tauri::command]
pub fn decision_answer(state: State<AppState>, id: u64, option: usize) -> Result<(), String> {
    let who = me(&state)?;
    let answered = service::<ThreadManager>(&state)?
        .answer(&who, id, option)
        .map_err(|e| e.to_string())?;
    if let Answered::Project { project, text } = answered {
        let chat = service::<ProjectChat>(&state)?;
        tauri::async_runtime::spawn_blocking(move || {
            if let Err(e) = chat.send(&who, project, &text) {
                eprintln!("[clanky] the project chat could not take the answer: {e}");
            }
        });
    }
    Ok(())
}

#[tauri::command]
pub fn project_chat_lines(state: State<AppState>, id: u64) -> Result<Vec<ProjectChatLine>, String> {
    let who = me(&state)?;
    service::<ProjectService>(&state)?
        .get(&who, ProjectId(id))
        .map_err(|e| e.to_string())?;
    Ok(service::<ProjectChat>(&state)?.lines(ProjectId(id)))
}

/// Runs a whole turn, so it is async: the window stays responsive meanwhile.
#[tauri::command]
pub async fn project_chat_send(
    state: State<'_, AppState>,
    id: u64,
    text: String,
) -> Result<String, String> {
    let (who, chat) = {
        let who = service::<Directory>(&state)?.resolve("desktop", None);
        (who, service::<ProjectChat>(&state)?)
    };
    tauri::async_runtime::spawn_blocking(move || chat.send(&who, ProjectId(id), &text))
        .await
        .map_err(|e| e.to_string())?
}

/// The CDNs an HTML artifact may load from once its owner turns network access on.
const ARTIFACT_CDNS: &str =
    "https://cdnjs.cloudflare.com https://cdn.jsdelivr.net https://unpkg.com";

/// The policy an HTML artifact runs under: inline scripts and styles, no network unless
/// the owner allowed the CDNs, and a sandbox without the app's origin.
fn artifact_policy(network: bool) -> String {
    let cdn = if network { ARTIFACT_CDNS } else { "" };
    format!(
        "default-src 'none'; script-src 'unsafe-inline' {cdn}; style-src 'unsafe-inline' {cdn}; \
         img-src data: blob: {cdn}; font-src data: {cdn}; media-src data: blob:; \
         form-action 'none'; base-uri 'none'; sandbox allow-scripts"
    )
}

/// Serves HTML artifacts on their own scheme, `artifact://localhost/<id>-<version>`, so
/// the preview gets its own content security policy instead of the app's. The projects
/// window shows it in an iframe sandboxed without same-origin, so the page can't reach
/// the app, its commands or other artifacts.
pub fn artifact_protocol(
    app: &AppHandle,
    request: &tauri::http::Request<Vec<u8>>,
) -> tauri::http::Response<Vec<u8>> {
    use tauri::http::{header, Response, StatusCode};
    let fail = |status: StatusCode, text: &str| {
        Response::builder()
            .status(status)
            .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
            .body(text.as_bytes().to_vec())
            .unwrap()
    };
    let path = request.uri().path().trim_start_matches('/');
    let Some((id, version)) = path
        .split_once('-')
        .and_then(|(a, v)| Some((a.parse::<u64>().ok()?, v.parse::<u32>().ok()?)))
    else {
        return fail(StatusCode::NOT_FOUND, "not found");
    };
    let state = app.state::<AppState>();
    let read = me(&state).and_then(|who| {
        service::<ArtifactService>(&state)?
            .read(&who, ArtifactId(id), Some(version))
            .map_err(|e| e.to_string())
    });
    match read {
        Ok((a, content)) if matches!(a.kind, ArtifactKind::Html) => Response::builder()
            .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
            .header("Content-Security-Policy", artifact_policy(a.network))
            .header("X-Content-Type-Options", "nosniff")
            .header(header::CACHE_CONTROL, "no-store")
            .body(content.into_bytes())
            .unwrap(),
        Ok(_) => fail(StatusCode::NOT_FOUND, "not an HTML artifact"),
        Err(_) => fail(StatusCode::NOT_FOUND, "not found"),
    }
}

#[cfg(test)]
mod tests {
    use super::artifact_policy;

    #[test]
    fn artifact_policy_blocks_the_network_unless_allowed() {
        let off = artifact_policy(false);
        assert!(off.starts_with("default-src 'none'"));
        assert!(!off.contains("https://"));
        assert!(off.contains("sandbox allow-scripts"));
        let on = artifact_policy(true);
        assert!(on.contains("https://cdn.jsdelivr.net"));
        assert!(!on.contains("connect-src"));
    }
}
