//! What a coding run knows about its project.
//!
//! Mirrors `clanky_agent::project::ProjectContext` (ADR 0003) field for field, so the
//! switch to that type is a one-line change once it is on `main`.

use clanky_agent::{Project, ProjectId, Source};
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectContext {
    pub project: ProjectId,
    pub name: String,
    /// Standing rules of the project, passed to the agent verbatim.
    pub instructions: String,
    /// The repository coding agents work on (in a worktree of it).
    pub repo: Option<PathBuf>,
    /// Other sources the agent may read.
    pub extra_dirs: Vec<PathBuf>,
}

impl ProjectContext {
    /// Builds the context of a project the caller already has access to.
    pub fn of(project: &Project) -> Self {
        let mut repo = None;
        let mut extra_dirs = Vec::new();
        for source in &project.sources {
            match source {
                Source::Repo { path, .. } if repo.is_none() => repo = Some(path.clone()),
                Source::Repo { path, .. } | Source::Folder { path } => {
                    extra_dirs.push(path.clone())
                }
                Source::File { path } => {
                    if let Some(dir) = path.parent() {
                        extra_dirs.push(dir.to_path_buf());
                    }
                }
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
