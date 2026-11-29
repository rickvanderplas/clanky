//! Git worktrees: every task gets its own checkout on its own branch, so an agent never
//! touches the person's checkout or `main`.

use crate::summary::{FileChange, TestRun, TestState};
use clanky_agent::module::background_command;
use std::path::{Path, PathBuf};
use std::process::Output;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worktree {
    pub repo: PathBuf,
    pub path: PathBuf,
    pub branch: String,
    /// The commit the task started from.
    pub base: String,
}

fn git(dir: &Path, args: &[&str]) -> Result<Output, String> {
    let out = background_command("git")
        .args(args)
        .current_dir(dir)
        .output()
        .map_err(|e| format!("cannot run git: {e}"))?;
    if out.status.success() {
        Ok(out)
    } else {
        Err(format!(
            "git {}: {}",
            args.first().unwrap_or(&""),
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

fn git_text(dir: &Path, args: &[&str]) -> Result<String, String> {
    git(dir, args).map(|o| String::from_utf8_lossy(&o.stdout).trim_end().to_string())
}

/// Lowercase words joined by `-`, at most 40 characters, for branch names.
pub fn slug(text: &str) -> String {
    let mut out = String::new();
    for word in text
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
    {
        if out.len() + word.len() + 1 > 40 {
            break;
        }
        if !out.is_empty() {
            out.push('-');
        }
        out.push_str(&word.to_ascii_lowercase());
    }
    if out.is_empty() {
        "task".into()
    } else {
        out
    }
}

/// Internal git identity for checkpoints, which never leave the local repository.
const CHECKPOINT_ID: [&str; 4] = [
    "-c",
    "user.name=Clanky",
    "-c",
    "user.email=clanky@localhost",
];

impl Worktree {
    /// Creates `<workdir>/<task>` on a new branch `feat/task-<task>-<slug>` from the
    /// repository's current `HEAD`.
    pub fn create(repo: &Path, workdir: &Path, task: u64, goal: &str) -> Result<Self, String> {
        let base = git_text(repo, &["rev-parse", "HEAD"]).map_err(|e| {
            format!(
                "{} is not a git repository with commits ({e})",
                repo.display()
            )
        })?;
        std::fs::create_dir_all(workdir).map_err(|e| e.to_string())?;
        let path = workdir.join(format!("task-{task}"));
        let branch = format!("feat/task-{task}-{}", slug(goal));
        git(
            repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                &branch,
                &path.display().to_string(),
                &base,
            ],
        )?;
        Ok(Self {
            repo: repo.to_path_buf(),
            path,
            branch,
            base,
        })
    }

    /// Records the current files without changing the branch; returns the snapshot id.
    pub fn checkpoint(&self) -> Result<String, String> {
        git(&self.path, &["add", "-A"])?;
        let mut args = CHECKPOINT_ID.to_vec();
        args.extend(["stash", "create"]);
        let sha = git_text(&self.path, &args)?;
        git(&self.path, &["reset", "-q"])?;
        // `stash create` prints nothing when there is nothing to record.
        if sha.is_empty() {
            git_text(&self.path, &["rev-parse", "HEAD"])
        } else {
            Ok(sha)
        }
    }

    /// Puts the files back as they were at `checkpoint`.
    pub fn restore(&self, checkpoint: &str) -> Result<(), String> {
        git(&self.path, &["reset", "-q"])?;
        git(
            &self.path,
            &[
                "restore",
                "--source",
                checkpoint,
                "--staged",
                "--worktree",
                "--",
                ".",
            ],
        )?;
        git(&self.path, &["clean", "-fdq"])?;
        Ok(())
    }

    /// Changed files against the base, including new files.
    pub fn changes(&self) -> Result<Vec<FileChange>, String> {
        git(&self.path, &["add", "-A", "-N"])?;
        let numstat = git_text(&self.path, &["diff", "--numstat", &self.base])?;
        Ok(numstat
            .lines()
            .filter_map(FileChange::parse_numstat)
            .collect())
    }

    /// The full patch against the base.
    pub fn diff(&self) -> Result<String, String> {
        git(&self.path, &["add", "-A", "-N"])?;
        git_text(&self.path, &["diff", &self.base])
    }

    /// Commits everything on the task branch with the person's own git identity and
    /// removes the worktree. The branch stays for a pull request.
    pub fn accept(&self, message: &str) -> Result<(), String> {
        git(&self.path, &["add", "-A"])?;
        let dirty = !git_text(&self.path, &["status", "--porcelain"])?.is_empty();
        if dirty {
            git(&self.path, &["commit", "-q", "-m", message])?;
        }
        self.remove_checkout()
    }

    /// Throws the work away: worktree and branch.
    pub fn discard(&self) -> Result<(), String> {
        self.remove_checkout()?;
        git(&self.repo, &["branch", "-q", "-D", &self.branch])?;
        Ok(())
    }

    fn remove_checkout(&self) -> Result<(), String> {
        git(
            &self.repo,
            &[
                "worktree",
                "remove",
                "--force",
                &self.path.display().to_string(),
            ],
        )?;
        Ok(())
    }
}

/// Guesses the test command of a repository.
pub fn detect_test_command(dir: &Path) -> Option<String> {
    if dir.join("Cargo.toml").is_file() {
        return Some("cargo test --workspace --quiet".into());
    }
    let package = std::fs::read_to_string(dir.join("package.json")).ok()?;
    let v: serde_json::Value = serde_json::from_str(&package).ok()?;
    v["scripts"]["test"]
        .is_string()
        .then(|| "npm test --silent".into())
}

/// Runs `command` through the platform shell in `dir`.
pub fn run_tests(dir: &Path, command: &str) -> TestRun {
    let started = std::time::Instant::now();
    let (shell, flag) = if cfg!(windows) {
        ("cmd", "/C")
    } else {
        ("sh", "-c")
    };
    let out = background_command(shell)
        .args([flag, command])
        .current_dir(dir)
        .output();
    let (state, output) = match out {
        Ok(o) => {
            let mut text = String::from_utf8_lossy(&o.stdout).into_owned();
            text.push_str(&String::from_utf8_lossy(&o.stderr));
            let state = if o.status.success() {
                TestState::Passed
            } else {
                TestState::Failed
            };
            (state, text)
        }
        Err(e) => (TestState::Failed, format!("cannot run \"{command}\": {e}")),
    };
    TestRun {
        command: Some(command.into()),
        state,
        output_tail: tail(&output, 40),
        seconds: started.elapsed().as_secs(),
    }
}

fn tail(text: &str, lines: usize) -> String {
    let all: Vec<&str> = text.lines().collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo() -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "clanky-wt-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let repo = root.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q"]).unwrap();
        std::fs::write(repo.join("lib.rs"), "pub fn a() {}\n").unwrap();
        git(&repo, &["add", "-A"]).unwrap();
        let mut args = CHECKPOINT_ID.to_vec();
        args.extend(["commit", "-q", "-m", "init"]);
        git(&repo, &args).unwrap();
        (repo, root.join("work"))
    }

    #[test]
    fn slugs_are_branch_safe() {
        assert_eq!(
            slug("Fix the Safari export button!"),
            "fix-the-safari-export-button"
        );
        assert_eq!(slug("???"), "task");
        assert!(slug(&"word ".repeat(30)).len() <= 40);
    }

    #[test]
    fn worktree_lifecycle() {
        let (repo, work) = repo();
        let wt = Worktree::create(&repo, &work, 7, "Add b").unwrap();
        assert_eq!(wt.branch, "feat/task-7-add-b");
        let start = wt.checkpoint().unwrap();

        std::fs::write(wt.path.join("lib.rs"), "pub fn a() {}\npub fn b() {}\n").unwrap();
        std::fs::write(wt.path.join("new.rs"), "x\n").unwrap();
        let changes = wt.changes().unwrap();
        let paths: Vec<_> = changes.iter().map(|c| c.path.as_str()).collect();
        assert_eq!(paths, ["lib.rs", "new.rs"]);
        assert_eq!(changes[0].added, 1);
        assert!(wt.diff().unwrap().contains("+pub fn b() {}"));

        let after = wt.checkpoint().unwrap();
        wt.restore(&start).unwrap();
        assert!(wt.changes().unwrap().is_empty());
        assert!(!wt.path.join("new.rs").exists());
        wt.restore(&after).unwrap();
        assert_eq!(wt.changes().unwrap().len(), 2);

        wt.discard().unwrap();
        assert!(!wt.path.exists());
        assert!(git_text(&repo, &["branch", "--list", "feat/task-7-add-b"])
            .unwrap()
            .is_empty());
    }

    #[test]
    fn runs_tests_in_the_shell() {
        let dir = std::env::temp_dir();
        assert_eq!(run_tests(&dir, "exit 0").state, TestState::Passed);
        let failed = run_tests(&dir, "echo boom && exit 3");
        assert_eq!(failed.state, TestState::Failed);
        assert!(failed.output_tail.contains("boom"));
    }
}
