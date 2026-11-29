//! Artifacts: versioned outputs Clanky makes and shows, such as an HTML preview, a
//! document or a diagram (ADR 0003, section 6).
//!
//! Versions are append-only: an update or a restore adds a version. Access follows the
//! project role for project artifacts, and the owner alone for the others.

use crate::identity::{Principal, Role, UserId};
use crate::project::{ProjectId, ProjectRole, ProjectService};
use crate::tool::{Effect, Tool, ToolContext, ToolError, ToolSpec};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fmt;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ArtifactId(pub u64);

impl fmt::Display for ArtifactId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ArtifactKind {
    Html,
    Markdown,
    Svg,
    Mermaid,
    Code { lang: String },
}

impl ArtifactKind {
    pub fn parse(kind: &str, lang: Option<&str>) -> Result<Self, String> {
        Ok(match kind {
            "html" => Self::Html,
            "markdown" => Self::Markdown,
            "svg" => Self::Svg,
            "mermaid" => Self::Mermaid,
            "code" => Self::Code {
                lang: lang.unwrap_or("text").to_lowercase(),
            },
            other => return Err(format!("unknown artifact kind \"{other}\"")),
        })
    }

    /// File extension for "Save as file".
    pub fn extension(&self) -> &str {
        match self {
            Self::Html => "html",
            Self::Markdown => "md",
            Self::Svg => "svg",
            Self::Mermaid => "mmd",
            Self::Code { lang } => match lang.as_str() {
                "rust" => "rs",
                "python" => "py",
                "javascript" => "js",
                "typescript" => "ts",
                "json" => "json",
                "toml" => "toml",
                "yaml" => "yaml",
                "shell" | "bash" => "sh",
                _ => "txt",
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Artifact {
    pub id: ArtifactId,
    pub project: Option<ProjectId>,
    pub owner: UserId,
    pub title: String,
    pub kind: ArtifactKind,
    /// Number of versions; the latest is `versions`.
    pub versions: u32,
    /// HTML may load from the fixed CDN list. Off by default.
    pub network: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArtifactError {
    NotFound,
    NotAllowed,
    Invalid(String),
}

impl fmt::Display for ArtifactError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => f.write_str("artifact not found"),
            Self::NotAllowed => f.write_str("not allowed to change this artifact"),
            Self::Invalid(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for ArtifactError {}

/// Artifact storage. Callers go through [`ArtifactService`], which does the access checks.
pub trait ArtifactStore: Send + Sync {
    /// Saves a new artifact with `content` as version 1.
    fn create(&self, artifact: Artifact, content: &str) -> Artifact;
    /// Appends a version and returns its number.
    fn add_version(&self, id: ArtifactId, content: &str) -> Option<u32>;
    fn get(&self, id: ArtifactId) -> Option<Artifact>;
    fn content(&self, id: ArtifactId, version: u32) -> Option<String>;
    fn all(&self) -> Vec<Artifact>;
    fn set_network(&self, id: ArtifactId, on: bool);
    fn remove_project(&self, project: ProjectId);
}

/// An artifact with the content of each version, oldest first.
type Stored = (Artifact, Vec<String>);

#[derive(Default)]
pub struct InMemoryArtifacts {
    inner: Mutex<(u64, Vec<Stored>)>,
}

impl InMemoryArtifacts {
    pub fn new() -> Self {
        Self::default()
    }
}

impl ArtifactStore for InMemoryArtifacts {
    fn create(&self, mut artifact: Artifact, content: &str) -> Artifact {
        let mut inner = self.inner.lock().unwrap();
        inner.0 += 1;
        artifact.id = ArtifactId(inner.0);
        artifact.versions = 1;
        inner.1.push((artifact.clone(), vec![content.to_string()]));
        artifact
    }

    fn add_version(&self, id: ArtifactId, content: &str) -> Option<u32> {
        let mut inner = self.inner.lock().unwrap();
        let (a, versions) = inner.1.iter_mut().find(|(a, _)| a.id == id)?;
        versions.push(content.to_string());
        a.versions = versions.len() as u32;
        Some(a.versions)
    }

    fn get(&self, id: ArtifactId) -> Option<Artifact> {
        let inner = self.inner.lock().unwrap();
        inner
            .1
            .iter()
            .find(|(a, _)| a.id == id)
            .map(|(a, _)| a.clone())
    }

    fn content(&self, id: ArtifactId, version: u32) -> Option<String> {
        let inner = self.inner.lock().unwrap();
        let (_, versions) = inner.1.iter().find(|(a, _)| a.id == id)?;
        versions.get((version as usize).checked_sub(1)?).cloned()
    }

    fn all(&self) -> Vec<Artifact> {
        let inner = self.inner.lock().unwrap();
        inner.1.iter().map(|(a, _)| a.clone()).collect()
    }

    fn set_network(&self, id: ArtifactId, on: bool) {
        let mut inner = self.inner.lock().unwrap();
        if let Some((a, _)) = inner.1.iter_mut().find(|(a, _)| a.id == id) {
            a.network = on;
        }
    }

    fn remove_project(&self, project: ProjectId) {
        let mut inner = self.inner.lock().unwrap();
        inner.1.retain(|(a, _)| a.project != Some(project));
    }
}

/// One text replacement for [`ArtifactService::edit`]; `old` must occur exactly once.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Edit {
    pub old: String,
    pub new: String,
}

/// The `ArtifactService` provided by the `agent` module.
pub struct ArtifactService {
    store: Arc<dyn ArtifactStore>,
    projects: Arc<ProjectService>,
}

const MAX_BYTES: usize = 2 * 1024 * 1024;

impl ArtifactService {
    pub fn new(store: Arc<dyn ArtifactStore>, projects: Arc<ProjectService>) -> Self {
        Self { store, projects }
    }

    /// Creates an artifact, in `project` when given.
    pub fn create(
        &self,
        who: &Principal,
        project: Option<ProjectId>,
        title: &str,
        kind: ArtifactKind,
        content: &str,
    ) -> Result<Artifact, ArtifactError> {
        match project {
            Some(id) => {
                if !self.role(who, id).is_some_and(ProjectRole::can_write) {
                    return Err(ArtifactError::NotAllowed);
                }
            }
            None if !trusted(who) => return Err(ArtifactError::NotAllowed),
            None => {}
        }
        let title = title.trim();
        if title.is_empty() || title.chars().count() > 120 {
            return Err(ArtifactError::Invalid(
                "a title has 1 to 120 characters".into(),
            ));
        }
        check_size(content)?;
        Ok(self.store.create(
            Artifact {
                id: ArtifactId(0),
                project,
                owner: who.user.clone(),
                title: title.to_string(),
                kind,
                versions: 0,
                network: false,
            },
            content,
        ))
    }

    /// Replaces the content: adds a version.
    pub fn update(
        &self,
        who: &Principal,
        id: ArtifactId,
        content: &str,
    ) -> Result<Artifact, ArtifactError> {
        self.writable(who, id)?;
        check_size(content)?;
        self.store
            .add_version(id, content)
            .ok_or(ArtifactError::NotFound)?;
        self.store.get(id).ok_or(ArtifactError::NotFound)
    }

    /// Applies `edits` to the latest version and saves the result as a new version.
    pub fn edit(
        &self,
        who: &Principal,
        id: ArtifactId,
        edits: &[Edit],
    ) -> Result<Artifact, ArtifactError> {
        let artifact = self.writable(who, id)?;
        let mut content = self
            .store
            .content(id, artifact.versions)
            .ok_or(ArtifactError::NotFound)?;
        for (i, e) in edits.iter().enumerate() {
            if e.old.is_empty() || content.matches(e.old.as_str()).count() != 1 {
                return Err(ArtifactError::Invalid(format!(
                    "edit {} must match exactly once",
                    i + 1
                )));
            }
            content = content.replacen(e.old.as_str(), &e.new, 1);
        }
        self.update(who, id, &content)
    }

    /// Adds a copy of an older version as the newest one.
    pub fn restore(
        &self,
        who: &Principal,
        id: ArtifactId,
        version: u32,
    ) -> Result<Artifact, ArtifactError> {
        self.writable(who, id)?;
        let content = self
            .store
            .content(id, version)
            .ok_or_else(|| ArtifactError::Invalid(format!("no version {version}")))?;
        self.update(who, id, &content)
    }

    /// The artifact and the content of `version` (latest when `None`).
    pub fn read(
        &self,
        who: &Principal,
        id: ArtifactId,
        version: Option<u32>,
    ) -> Result<(Artifact, String), ArtifactError> {
        let artifact = self.readable(who, id)?;
        let version = version.unwrap_or(artifact.versions);
        let content = self
            .store
            .content(id, version)
            .ok_or_else(|| ArtifactError::Invalid(format!("no version {version}")))?;
        Ok((artifact, content))
    }

    /// Artifacts of `project`, or the speaker's own artifacts outside projects; newest first.
    pub fn list(&self, who: &Principal, project: Option<ProjectId>) -> Vec<Artifact> {
        if let Some(id) = project {
            if self.role(who, id).is_none() {
                return Vec::new();
            }
        } else if !trusted(who) {
            return Vec::new();
        }
        let mut list: Vec<Artifact> = self
            .store
            .all()
            .into_iter()
            .filter(|a| a.project == project && (project.is_some() || a.owner == who.user))
            .collect();
        list.sort_by_key(|a| std::cmp::Reverse(a.id));
        list
    }

    /// Switches network access for an HTML artifact. Needs the project owner, or the
    /// artifact's owner outside projects.
    pub fn set_network(
        &self,
        who: &Principal,
        id: ArtifactId,
        on: bool,
    ) -> Result<Artifact, ArtifactError> {
        let artifact = self.readable(who, id)?;
        let allowed = match artifact.project {
            Some(p) => self.role(who, p).is_some_and(ProjectRole::can_manage),
            None => artifact.owner == who.user,
        };
        if !allowed {
            return Err(ArtifactError::NotAllowed);
        }
        if artifact.kind != ArtifactKind::Html {
            return Err(ArtifactError::Invalid(
                "only HTML artifacts use the network".into(),
            ));
        }
        self.store.set_network(id, on);
        self.store.get(id).ok_or(ArtifactError::NotFound)
    }

    fn role(&self, who: &Principal, project: ProjectId) -> Option<ProjectRole> {
        let p = self.projects.get(who, project).ok()?;
        p.role_of(who)
    }

    fn readable(&self, who: &Principal, id: ArtifactId) -> Result<Artifact, ArtifactError> {
        let artifact = self.store.get(id).ok_or(ArtifactError::NotFound)?;
        let visible = match artifact.project {
            Some(p) => self.role(who, p).is_some(),
            None => trusted(who) && artifact.owner == who.user,
        };
        // Hide what the speaker may not see, so ids cannot be probed.
        visible.then_some(artifact).ok_or(ArtifactError::NotFound)
    }

    fn writable(&self, who: &Principal, id: ArtifactId) -> Result<Artifact, ArtifactError> {
        let artifact = self.readable(who, id)?;
        let allowed = match artifact.project {
            Some(p) => self.role(who, p).is_some_and(ProjectRole::can_write),
            None => true,
        };
        allowed.then_some(artifact).ok_or(ArtifactError::NotAllowed)
    }
}

fn trusted(who: &Principal) -> bool {
    who.is_verified() && who.role != Role::Guest
}

fn check_size(content: &str) -> Result<(), ArtifactError> {
    if content.len() > MAX_BYTES {
        return Err(ArtifactError::Invalid(
            "artifact is larger than 2 MB".into(),
        ));
    }
    Ok(())
}

fn spec(name: &str, description: &str, effect: Effect, schema: Value) -> ToolSpec {
    ToolSpec {
        name: name.into(),
        description: description.into(),
        input_schema: schema,
        effect,
    }
}

fn id_arg(input: &Value) -> Result<ArtifactId, ToolError> {
    input["id"]
        .as_u64()
        .map(ArtifactId)
        .ok_or_else(|| "missing \"id\"".into())
}

/// `artifact_create`, `artifact_update`, `artifact_read` and `artifact_list`.
pub fn tools(service: Arc<ArtifactService>) -> Vec<ArtifactTool> {
    let kinds = json!(["html", "markdown", "svg", "mermaid", "code"]);
    vec![
        ArtifactTool {
            service: service.clone(),
            action: Action::Create,
            spec: spec(
                "artifact_create",
                "Make something the user can look at: an HTML page, a Markdown document, \
                 an SVG or Mermaid diagram, or code. Saved in the open project, if any.",
                Effect::Write,
                json!({
                    "type": "object",
                    "properties": {
                        "title": {"type": "string"},
                        "kind": {"type": "string", "enum": kinds},
                        "lang": {"type": "string", "description": "Language when kind is code"},
                        "content": {"type": "string"}
                    },
                    "required": ["title", "kind", "content"]
                }),
            ),
        },
        ArtifactTool {
            service: service.clone(),
            action: Action::Update,
            spec: spec(
                "artifact_update",
                "Change an artifact; adds a version. Give either the full new content or \
                 edits, each replacing text that occurs exactly once.",
                Effect::Write,
                json!({
                    "type": "object",
                    "properties": {
                        "id": {"type": "integer"},
                        "content": {"type": "string"},
                        "edits": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {"old": {"type": "string"}, "new": {"type": "string"}},
                                "required": ["old", "new"]
                            }
                        }
                    },
                    "required": ["id"]
                }),
            ),
        },
        ArtifactTool {
            service: service.clone(),
            action: Action::Read,
            spec: spec(
                "artifact_read",
                "Read an artifact's content, the latest version unless one is given.",
                Effect::Read,
                json!({
                    "type": "object",
                    "properties": {"id": {"type": "integer"}, "version": {"type": "integer"}},
                    "required": ["id"]
                }),
            ),
        },
        ArtifactTool {
            service,
            action: Action::List,
            spec: spec(
                "artifact_list",
                "List the artifacts of the open project, or the user's own outside projects.",
                Effect::Read,
                json!({"type": "object", "properties": {}}),
            ),
        },
    ]
}

enum Action {
    Create,
    Update,
    Read,
    List,
}

pub struct ArtifactTool {
    service: Arc<ArtifactService>,
    action: Action,
    spec: ToolSpec,
}

impl Tool for ArtifactTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn call(&self, ctx: &ToolContext, input: Value) -> Result<String, ToolError> {
        let who = ctx.principal;
        let svc = &self.service;
        let fail = |e: ArtifactError| ToolError(e.to_string());
        match self.action {
            Action::Create => {
                let kind = ArtifactKind::parse(
                    input["kind"].as_str().ok_or("missing \"kind\"")?,
                    input["lang"].as_str(),
                )?;
                let a = svc
                    .create(
                        who,
                        ctx.project.map(|p| p.id),
                        input["title"].as_str().ok_or("missing \"title\"")?,
                        kind,
                        input["content"].as_str().ok_or("missing \"content\"")?,
                    )
                    .map_err(fail)?;
                Ok(format!("Created artifact {} \"{}\".", a.id, a.title))
            }
            Action::Update => {
                let id = id_arg(&input)?;
                let a = if let Some(content) = input["content"].as_str() {
                    svc.update(who, id, content)
                } else if input["edits"].is_array() {
                    let edits: Vec<Edit> = serde_json::from_value(input["edits"].clone())
                        .map_err(|e| e.to_string())?;
                    svc.edit(who, id, &edits)
                } else {
                    return Err("give \"content\" or \"edits\"".into());
                }
                .map_err(fail)?;
                Ok(format!(
                    "Artifact {} is now at version {}.",
                    a.id, a.versions
                ))
            }
            Action::Read => {
                let version = input["version"].as_u64().map(|v| v as u32);
                let (a, content) = svc.read(who, id_arg(&input)?, version).map_err(fail)?;
                Ok(format!(
                    "Artifact {} \"{}\", version {} of {}:\n{content}",
                    a.id,
                    a.title,
                    version.unwrap_or(a.versions),
                    a.versions
                ))
            }
            Action::List => {
                let list = svc.list(who, ctx.project.map(|p| p.id));
                if list.is_empty() {
                    return Ok("No artifacts.".into());
                }
                Ok(list
                    .iter()
                    .map(|a| format!("- {} \"{}\" ({:?}, v{})", a.id, a.title, a.kind, a.versions))
                    .collect::<Vec<_>>()
                    .join("\n"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::Assurance;
    use crate::memory::InMemoryStore;
    use crate::project::{InMemoryProjects, ProjectRole};

    fn p(id: &str, role: Role) -> Principal {
        Principal {
            user: UserId::new(id),
            role,
            assurance: Assurance::Verified,
            display_name: id.into(),
        }
    }

    fn setup() -> (ArtifactService, Arc<ProjectService>) {
        let projects = Arc::new(ProjectService::new(
            Arc::new(InMemoryProjects::new()),
            Arc::new(InMemoryStore::new()),
        ));
        (
            ArtifactService::new(Arc::new(InMemoryArtifacts::new()), projects.clone()),
            projects,
        )
    }

    #[test]
    fn versions_are_append_only() {
        let (svc, _) = setup();
        let me = p("o", Role::Owner);
        let a = svc
            .create(
                &me,
                None,
                "Plan",
                ArtifactKind::Markdown,
                "# Plan\nStep one",
            )
            .unwrap();
        assert_eq!(a.versions, 1);
        let a = svc
            .edit(
                &me,
                a.id,
                &[Edit {
                    old: "one".into(),
                    new: "two".into(),
                }],
            )
            .unwrap();
        assert_eq!(a.versions, 2);
        assert_eq!(svc.read(&me, a.id, None).unwrap().1, "# Plan\nStep two");
        assert!(svc
            .edit(
                &me,
                a.id,
                &[Edit {
                    old: "missing".into(),
                    new: "x".into(),
                }],
            )
            .is_err());
        let a = svc.restore(&me, a.id, 1).unwrap();
        assert_eq!(a.versions, 3);
        assert_eq!(svc.read(&me, a.id, None).unwrap().1, "# Plan\nStep one");
        assert_eq!(svc.read(&me, a.id, Some(2)).unwrap().1, "# Plan\nStep two");
    }

    #[test]
    fn access_follows_project_roles() {
        let (svc, projects) = setup();
        let owner = p("o", Role::Owner);
        let viewer = p("v", Role::Member);
        let stranger = p("s", Role::Member);
        let project = projects.create(&owner, "Site").unwrap();
        projects
            .set_member(&owner, project.id, &viewer.user, Some(ProjectRole::Viewer))
            .unwrap();
        let a = svc
            .create(
                &owner,
                Some(project.id),
                "Home",
                ArtifactKind::Html,
                "<h1>Hi</h1>",
            )
            .unwrap();

        assert!(svc.read(&viewer, a.id, None).is_ok());
        assert_eq!(
            svc.update(&viewer, a.id, "<h1>Bye</h1>"),
            Err(ArtifactError::NotAllowed)
        );
        assert_eq!(
            svc.read(&stranger, a.id, None),
            Err(ArtifactError::NotFound)
        );
        assert_eq!(svc.list(&viewer, Some(project.id)).len(), 1);
        assert!(svc.list(&stranger, Some(project.id)).is_empty());
        assert!(svc.list(&owner, None).is_empty());
        assert_eq!(
            svc.create(&viewer, Some(project.id), "X", ArtifactKind::Html, ""),
            Err(ArtifactError::NotAllowed)
        );

        // Network is off by default and only the project owner turns it on.
        assert!(!a.network);
        assert_eq!(
            svc.set_network(&viewer, a.id, true),
            Err(ArtifactError::NotAllowed)
        );
        assert!(svc.set_network(&owner, a.id, true).unwrap().network);

        // Personal artifacts are the owner's alone; guests get none.
        let mine = svc
            .create(&viewer, None, "Notes", ArtifactKind::Markdown, "x")
            .unwrap();
        assert_eq!(
            svc.read(&owner, mine.id, None),
            Err(ArtifactError::NotFound)
        );
        assert!(svc
            .create(&Principal::guest(), None, "X", ArtifactKind::Markdown, "x")
            .is_err());
    }
}
