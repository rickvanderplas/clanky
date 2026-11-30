//! Projects: a goal with its own instructions, sources, members and memory
//! (see `docs/adr/0003-projects-and-artifacts.md`).
//!
//! [`ProjectService`] checks every call against the caller's project role, so code
//! cannot read or change a project the speaker is not a member of.

use crate::artifact::ArtifactStore;
use crate::identity::{Principal, Role, UserId};
use crate::memory::MemoryStore;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ProjectId(pub u64);

impl fmt::Display for ProjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// What a member may do in a project. Narrows the ADR 0001 permissions, never widens them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectRole {
    /// Reads the project, its memory and artifacts.
    Viewer,
    /// Also writes memory, artifacts and instructions.
    Editor,
    /// Also changes members and sources, archives and deletes.
    Owner,
}

impl ProjectRole {
    pub fn can_write(self) -> bool {
        self >= Self::Editor
    }

    pub fn can_manage(self) -> bool {
        self == Self::Owner
    }
}

/// Something the project links to. Sources are read where they are, never copied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Source {
    /// A local git checkout; coding agents work in worktrees of it.
    Repo {
        path: PathBuf,
        #[serde(default)]
        remote: Option<String>,
    },
    Folder {
        path: PathBuf,
    },
    File {
        path: PathBuf,
    },
    /// A web page, fetched on demand.
    Web {
        url: String,
    },
}

impl Source {
    /// Short label for the context line, e.g. `repo clanky`.
    pub fn label(&self) -> String {
        let (kind, path) = match self {
            Self::Repo { path, .. } => ("repo", path),
            Self::Folder { path } => ("folder", path),
            Self::File { path } => ("file", path),
            Self::Web { url } => return format!("web {url}"),
        };
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        format!("{kind} {name}")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Member {
    pub user: UserId,
    pub role: ProjectRole,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    pub id: ProjectId,
    pub name: String,
    /// One line on what the project is for.
    #[serde(default)]
    pub description: String,
    pub owner: UserId,
    /// Standing rules written by the owner, passed to the model verbatim.
    pub instructions: String,
    pub sources: Vec<Source>,
    /// Members besides the owner.
    pub members: Vec<Member>,
    /// Recall household memories inside this project.
    pub include_household: bool,
    pub archived: bool,
}

impl Project {
    /// The speaker's role here. Only verified people with an account get one.
    pub fn role_of(&self, p: &Principal) -> Option<ProjectRole> {
        if !p.is_verified() || p.role == Role::Guest {
            return None;
        }
        if p.user == self.owner {
            return Some(ProjectRole::Owner);
        }
        self.members
            .iter()
            .find(|m| m.user == p.user)
            .map(|m| m.role)
    }
}

/// What a coding agent gets from a project (ADR 0003, section 5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectContext {
    pub project: ProjectId,
    pub name: String,
    /// The owner's instructions; empty when there are none.
    pub instructions: String,
    /// The first linked repository: the coding agent works in a worktree of it.
    pub repo: Option<PathBuf>,
    /// Other linked repositories and folders, readable by the agent.
    pub extra_dirs: Vec<PathBuf>,
}

impl ProjectContext {
    pub fn of(project: &Project) -> Self {
        let mut repo = None;
        let mut extra_dirs = Vec::new();
        for source in &project.sources {
            match source {
                Source::Repo { path, .. } if repo.is_none() => repo = Some(path.clone()),
                Source::Repo { path, .. } | Source::Folder { path } => {
                    extra_dirs.push(path.clone())
                }
                Source::File { .. } | Source::Web { .. } => {}
            }
        }
        Self {
            project: project.id,
            name: project.name.clone(),
            instructions: project.instructions.clone(),
            repo,
            extra_dirs,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectError {
    NotFound,
    NotAllowed,
    Invalid(String),
}

impl fmt::Display for ProjectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => f.write_str("project not found"),
            Self::NotAllowed => f.write_str("not allowed in this project"),
            Self::Invalid(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for ProjectError {}

/// Fields to change; `None` keeps the current value.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectUpdate {
    pub name: Option<String>,
    pub description: Option<String>,
    pub instructions: Option<String>,
    pub include_household: Option<bool>,
    pub archived: Option<bool>,
}

/// Project storage. Callers go through [`ProjectService`], which does the access checks.
pub trait ProjectStore: Send + Sync {
    fn insert(&self, project: Project) -> Project;
    fn get(&self, id: ProjectId) -> Option<Project>;
    fn all(&self) -> Vec<Project>;
    fn put(&self, project: Project);
    fn remove(&self, id: ProjectId) -> bool;
}

#[derive(Default)]
pub struct InMemoryProjects {
    inner: Mutex<(u64, Vec<Project>)>,
}

impl InMemoryProjects {
    pub fn new() -> Self {
        Self::default()
    }
}

impl ProjectStore for InMemoryProjects {
    fn insert(&self, mut project: Project) -> Project {
        let mut inner = self.inner.lock().unwrap();
        inner.0 += 1;
        project.id = ProjectId(inner.0);
        inner.1.push(project.clone());
        project
    }

    fn get(&self, id: ProjectId) -> Option<Project> {
        let inner = self.inner.lock().unwrap();
        inner.1.iter().find(|p| p.id == id).cloned()
    }

    fn all(&self) -> Vec<Project> {
        self.inner.lock().unwrap().1.clone()
    }

    fn put(&self, project: Project) {
        let mut inner = self.inner.lock().unwrap();
        if let Some(slot) = inner.1.iter_mut().find(|p| p.id == project.id) {
            *slot = project;
        }
    }

    fn remove(&self, id: ProjectId) -> bool {
        let mut inner = self.inner.lock().unwrap();
        let before = inner.1.len();
        inner.1.retain(|p| p.id != id);
        inner.1.len() != before
    }
}

/// The `ProjectService` provided by the `agent` module.
pub struct ProjectService {
    store: Arc<dyn ProjectStore>,
    memory: Arc<dyn MemoryStore>,
    artifacts: Option<Arc<dyn ArtifactStore>>,
}

impl ProjectService {
    pub fn new(store: Arc<dyn ProjectStore>, memory: Arc<dyn MemoryStore>) -> Self {
        Self {
            store,
            memory,
            artifacts: None,
        }
    }

    /// Deleting a project also deletes its artifacts from `artifacts`.
    pub fn with_artifacts(mut self, artifacts: Arc<dyn ArtifactStore>) -> Self {
        self.artifacts = Some(artifacts);
        self
    }

    /// Creates a project owned by `who`. Owners and members may create projects.
    pub fn create(&self, who: &Principal, name: &str) -> Result<Project, ProjectError> {
        if !who.is_verified() || !matches!(who.role, Role::Owner | Role::Member) {
            return Err(ProjectError::NotAllowed);
        }
        let name = valid_name(name)?;
        Ok(self.store.insert(Project {
            id: ProjectId(0),
            name,
            description: String::new(),
            owner: who.user.clone(),
            instructions: String::new(),
            sources: Vec::new(),
            members: Vec::new(),
            include_household: false,
            archived: false,
        }))
    }

    /// Projects `who` may open, archived ones only when asked, sorted by name.
    pub fn list(&self, who: &Principal, include_archived: bool) -> Vec<Project> {
        let mut list: Vec<Project> = self
            .store
            .all()
            .into_iter()
            .filter(|p| p.role_of(who).is_some() && (include_archived || !p.archived))
            .collect();
        list.sort_by_key(|p| p.name.to_lowercase());
        list
    }

    pub fn get(&self, who: &Principal, id: ProjectId) -> Result<Project, ProjectError> {
        self.with_role(who, id, |_| true).map(|(p, _)| p)
    }

    /// Instructions need an editor; name, household and archive need the owner.
    pub fn update(
        &self,
        who: &Principal,
        id: ProjectId,
        change: ProjectUpdate,
    ) -> Result<Project, ProjectError> {
        let owner_fields = change.name.is_some()
            || change.description.is_some()
            || change.include_household.is_some()
            || change.archived.is_some();
        let (mut project, _) = self.with_role(who, id, |r| {
            if owner_fields {
                r.can_manage()
            } else {
                r.can_write()
            }
        })?;
        if let Some(name) = change.name {
            project.name = valid_name(&name)?;
        }
        if let Some(text) = change.description {
            project.description = text.trim().to_string();
        }
        if let Some(text) = change.instructions {
            project.instructions = text.trim().to_string();
        }
        if let Some(on) = change.include_household {
            project.include_household = on;
        }
        if let Some(on) = change.archived {
            project.archived = on;
        }
        self.store.put(project.clone());
        Ok(project)
    }

    pub fn add_source(
        &self,
        who: &Principal,
        id: ProjectId,
        source: Source,
    ) -> Result<Project, ProjectError> {
        let (mut project, _) = self.with_role(who, id, ProjectRole::can_manage)?;
        if !project.sources.contains(&source) {
            project.sources.push(source);
        }
        self.store.put(project.clone());
        Ok(project)
    }

    pub fn remove_source(
        &self,
        who: &Principal,
        id: ProjectId,
        index: usize,
    ) -> Result<Project, ProjectError> {
        let (mut project, _) = self.with_role(who, id, ProjectRole::can_manage)?;
        if index >= project.sources.len() {
            return Err(ProjectError::Invalid("no such source".into()));
        }
        project.sources.remove(index);
        self.store.put(project.clone());
        Ok(project)
    }

    /// Puts a source at `index`, in place of the one there (`replace`) or before it.
    /// Undoing a removal puts it back where it was.
    pub fn put_source(
        &self,
        who: &Principal,
        id: ProjectId,
        index: usize,
        source: Source,
        replace: bool,
    ) -> Result<Project, ProjectError> {
        let (mut project, _) = self.with_role(who, id, ProjectRole::can_manage)?;
        if replace {
            let slot = project
                .sources
                .get_mut(index)
                .ok_or_else(|| ProjectError::Invalid("no such source".into()))?;
            *slot = source;
        } else if !project.sources.contains(&source) {
            let index = index.min(project.sources.len());
            project.sources.insert(index, source);
        }
        self.store.put(project.clone());
        Ok(project)
    }

    /// Adds, changes (`Some`) or removes (`None`) a member. The owner cannot be changed.
    pub fn set_member(
        &self,
        who: &Principal,
        id: ProjectId,
        user: &UserId,
        role: Option<ProjectRole>,
    ) -> Result<Project, ProjectError> {
        let (mut project, _) = self.with_role(who, id, ProjectRole::can_manage)?;
        if user == &project.owner || role == Some(ProjectRole::Owner) {
            return Err(ProjectError::Invalid("the owner cannot be changed".into()));
        }
        project.members.retain(|m| &m.user != user);
        if let Some(role) = role {
            project.members.push(Member {
                user: user.clone(),
                role,
            });
        }
        self.store.put(project.clone());
        Ok(project)
    }

    /// Deletes the project with all of its memory and artifacts.
    pub fn delete(&self, who: &Principal, id: ProjectId) -> Result<(), ProjectError> {
        self.with_role(who, id, ProjectRole::can_manage)?;
        self.store.remove(id);
        self.memory.purge_project(id);
        if let Some(artifacts) = &self.artifacts {
            artifacts.remove_project(id);
        }
        Ok(())
    }

    fn with_role(
        &self,
        who: &Principal,
        id: ProjectId,
        allowed: impl Fn(ProjectRole) -> bool,
    ) -> Result<(Project, ProjectRole), ProjectError> {
        let project = self.store.get(id).ok_or(ProjectError::NotFound)?;
        // Hide projects the speaker is not in, so ids cannot be probed.
        let role = project.role_of(who).ok_or(ProjectError::NotFound)?;
        if !allowed(role) {
            return Err(ProjectError::NotAllowed);
        }
        Ok((project, role))
    }
}

fn valid_name(name: &str) -> Result<String, ProjectError> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        return Err(ProjectError::Invalid(
            "a project name has 1 to 80 characters".into(),
        ));
    }
    Ok(name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::Assurance;
    use crate::memory::{InMemoryStore, Scope, UserScope};

    fn p(id: &str, role: Role, assurance: Assurance) -> Principal {
        Principal {
            user: UserId::new(id),
            role,
            assurance,
            display_name: id.into(),
        }
    }

    fn service() -> (ProjectService, Arc<InMemoryStore>) {
        let memory = Arc::new(InMemoryStore::new());
        (
            ProjectService::new(Arc::new(InMemoryProjects::new()), memory.clone()),
            memory,
        )
    }

    #[test]
    fn only_verified_owners_and_members_create_projects() {
        let (svc, _) = service();
        assert!(svc
            .create(&p("o", Role::Owner, Assurance::Verified), "Clanky")
            .is_ok());
        assert!(svc
            .create(&p("m", Role::Member, Assurance::Verified), "Trip")
            .is_ok());
        assert_eq!(
            svc.create(&p("k", Role::Child, Assurance::Verified), "X"),
            Err(ProjectError::NotAllowed)
        );
        assert_eq!(
            svc.create(&p("o", Role::Owner, Assurance::Claimed), "X"),
            Err(ProjectError::NotAllowed)
        );
        assert!(svc
            .create(&p("o", Role::Owner, Assurance::Verified), "  ")
            .is_err());
    }

    #[test]
    fn roles_gate_reads_and_changes() {
        let (svc, _) = service();
        let owner = p("o", Role::Owner, Assurance::Verified);
        let editor = p("e", Role::Member, Assurance::Verified);
        let viewer = p("v", Role::Member, Assurance::Verified);
        let stranger = p("s", Role::Member, Assurance::Verified);
        let editor_claimed = p("e", Role::Member, Assurance::Claimed);

        let id = svc.create(&owner, "Clanky").unwrap().id;
        svc.set_member(&owner, id, &editor.user, Some(ProjectRole::Editor))
            .unwrap();
        svc.set_member(&owner, id, &viewer.user, Some(ProjectRole::Viewer))
            .unwrap();

        assert_eq!(svc.get(&stranger, id), Err(ProjectError::NotFound));
        assert_eq!(svc.get(&editor_claimed, id), Err(ProjectError::NotFound));
        assert!(svc.get(&viewer, id).is_ok());
        assert_eq!(svc.list(&viewer, false).len(), 1);
        assert!(svc.list(&stranger, false).is_empty());

        let instructions = ProjectUpdate {
            instructions: Some("English only.".into()),
            ..Default::default()
        };
        assert_eq!(
            svc.update(&viewer, id, instructions.clone()),
            Err(ProjectError::NotAllowed)
        );
        assert_eq!(
            svc.update(&editor, id, instructions).unwrap().instructions,
            "English only."
        );
        let rename = ProjectUpdate {
            name: Some("Clanky app".into()),
            ..Default::default()
        };
        assert_eq!(
            svc.update(&editor, id, rename),
            Err(ProjectError::NotAllowed)
        );
        let repo = Source::Repo {
            path: "/src/clanky".into(),
            remote: None,
        };
        assert_eq!(
            svc.add_source(&editor, id, repo.clone()),
            Err(ProjectError::NotAllowed)
        );
        let project = svc.add_source(&owner, id, repo).unwrap();
        assert_eq!(project.sources[0].label(), "repo clanky");
        assert!(svc
            .set_member(&owner, id, &owner.user, Some(ProjectRole::Viewer))
            .is_err());
        assert_eq!(svc.delete(&editor, id), Err(ProjectError::NotAllowed));

        let project = svc
            .add_source(
                &owner,
                id,
                Source::Folder {
                    path: "/notes".into(),
                },
            )
            .unwrap();
        let ctx = ProjectContext::of(&project);
        assert_eq!(ctx.instructions, "English only.");
        assert_eq!(ctx.repo, Some(PathBuf::from("/src/clanky")));
        assert_eq!(ctx.extra_dirs, vec![PathBuf::from("/notes")]);
    }

    #[test]
    fn archived_projects_are_listed_only_when_asked() {
        let (svc, _) = service();
        let owner = p("o", Role::Owner, Assurance::Verified);
        let id = svc.create(&owner, "Old").unwrap().id;
        svc.create(&owner, "New").unwrap();
        svc.update(
            &owner,
            id,
            ProjectUpdate {
                archived: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(svc.list(&owner, false).len(), 1);
        assert_eq!(svc.list(&owner, true).len(), 2);
    }

    #[test]
    fn project_memory_stays_in_the_project() {
        let (svc, memory) = service();
        let owner = p("o", Role::Owner, Assurance::Verified);
        let viewer = p("v", Role::Member, Assurance::Verified);
        let stranger = p("s", Role::Member, Assurance::Verified);
        let a = svc.create(&owner, "A").unwrap();
        let b = svc.create(&owner, "B").unwrap();
        let a = svc
            .set_member(&owner, a.id, &viewer.user, Some(ProjectRole::Viewer))
            .unwrap();

        let in_a = UserScope::in_project(&owner, &a);
        memory
            .remember(&in_a, Scope::Project(a.id), "Branches are named feat/...")
            .unwrap();
        assert!(memory
            .remember(&in_a, Scope::Household, "Bins go out on Monday")
            .is_err());
        memory
            .remember(
                &UserScope::of(&owner),
                Scope::Household,
                "Bins go out on Monday",
            )
            .unwrap();

        // Readable by members inside the project, not elsewhere.
        assert_eq!(memory.recall(&in_a, "branches", 5).len(), 1);
        let viewer_in_a = UserScope::in_project(&viewer, &a);
        assert_eq!(memory.recall(&viewer_in_a, "branches", 5).len(), 1);
        assert!(memory
            .remember(&viewer_in_a, Scope::Project(a.id), "x")
            .is_err());
        assert!(memory
            .recall(&UserScope::in_project(&owner, &b), "branches", 5)
            .is_empty());
        assert!(memory
            .recall(&UserScope::of(&owner), "branches", 5)
            .is_empty());
        assert!(memory
            .recall(&UserScope::in_project(&stranger, &a), "branches", 5)
            .is_empty());

        // Household memory only when the project includes it.
        assert!(memory.recall(&in_a, "bins", 5).is_empty());
        let a = svc
            .update(
                &owner,
                a.id,
                ProjectUpdate {
                    include_household: Some(true),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(
            memory
                .recall(&UserScope::in_project(&owner, &a), "bins", 5)
                .len(),
            1
        );

        // Deleting the project deletes its memory.
        svc.delete(&owner, a.id).unwrap();
        assert!(memory
            .recall(&UserScope::in_project(&owner, &a), "branches", 5)
            .is_empty());
    }
}
