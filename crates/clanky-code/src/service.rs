//! [`CodeService`]: starts coding tasks, tracks their events and answers permissions.
//!
//! A task is one goal in one project: a worktree on its own branch, one agent session
//! (follow-up messages continue it), checkpoints after every turn and a verified
//! summary when the agent stops. The workspace UI and thread runners both use this.

use crate::backend::{CodingBackend, McpEndpoint, Run, RunSink, RunSpec};
use crate::context::ProjectContext;
use crate::event::{PermissionAnswer, PermissionRequest, TaskEvent, TaskState};
use crate::mcp::{McpServer, McpSession};
use crate::permission;
use crate::summary::{self, TestRun, TestState};
use crate::worktree::{self, Worktree};
use clanky_agent::{Decision, ModelProvider, Policy, Principal, Project, ThreadId};
use serde::Serialize;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex, RwLock, Weak};

pub type TaskId = u64;

/// A request to start a task.
#[derive(Clone)]
pub struct StartTask {
    pub principal: Principal,
    /// The project, already access-checked by the caller.
    pub project: Project,
    pub goal: String,
    /// Backend id; `None` uses the default.
    pub backend: Option<String>,
    /// Test command; `None` detects one from the repository.
    pub test_command: Option<String>,
    /// Agent session to continue.
    pub resume: Option<String>,
    /// The project thread this task works for; Clanky's tools see it.
    pub thread: Option<ThreadId>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TaskInfo {
    pub id: TaskId,
    pub goal: String,
    pub backend: String,
    /// Serialized as a string: random 63-bit project ids do not fit a JavaScript number.
    #[serde(serialize_with = "as_string")]
    pub project: u64,
    pub project_name: String,
    pub state: TaskState,
    pub branch: Option<String>,
    pub worktree: Option<PathBuf>,
    pub session: Option<String>,
    /// For an active task: the permission requests waiting for an answer.
    pub waiting: Vec<PermissionRequest>,
    /// The pull request opened for an accepted task.
    pub pull_request: Option<String>,
}

/// What a pull request for an accepted task is made of.
#[derive(Debug, Clone, PartialEq)]
pub struct PullRequestDraft {
    /// The repository the task branch lives in.
    pub repo: PathBuf,
    pub branch: String,
    pub title: String,
    pub body: String,
}

fn as_string<S: serde::Serializer>(v: &u64, s: S) -> Result<S::Ok, S::Error> {
    s.collect_str(v)
}

#[derive(Debug, Clone, Serialize)]
pub struct BackendInfo {
    pub id: String,
    pub name: String,
    pub available: bool,
}

type Listener = Arc<dyn Fn(TaskId, &TaskEvent) + Send + Sync>;

struct Task {
    id: TaskId,
    principal: Principal,
    project: Project,
    ctx: ProjectContext,
    goal: String,
    backend: Mutex<String>,
    test_command: Option<String>,
    resume: Option<String>,
    thread: Option<ThreadId>,
    state: Mutex<TaskState>,
    log: Mutex<Vec<TaskEvent>>,
    worktree: Mutex<Option<Worktree>>,
    run: Mutex<Option<Arc<dyn Run>>>,
    session: Mutex<Option<String>>,
    checkpoints: Mutex<Vec<String>>,
    pending: Mutex<HashMap<String, (PermissionRequest, Sender<PermissionAnswer>)>>,
    mcp_token: Mutex<Option<String>>,
    driving: Mutex<bool>,
    /// Set while the task moves to another agent; the old run's end is not a failure.
    switching: std::sync::atomic::AtomicBool,
    pull_request: Mutex<Option<String>>,
}

struct Inner {
    backends: Vec<Arc<dyn CodingBackend>>,
    default_backend: RwLock<String>,
    policy: Arc<Policy>,
    mcp: Option<McpServer>,
    workdir: PathBuf,
    narrator: RwLock<Option<Arc<dyn ModelProvider>>>,
    tasks: Mutex<HashMap<TaskId, Arc<Task>>>,
    listeners: RwLock<Vec<Listener>>,
    next: AtomicU64,
}

#[derive(Clone)]
pub struct CodeService {
    inner: Arc<Inner>,
}

impl CodeService {
    /// `mcp` serves Clanky's tools and permission prompt to agents; without it, agents
    /// run with only their own tools and Claude Code cannot ask for permission.
    pub fn new(
        backends: Vec<Arc<dyn CodingBackend>>,
        policy: Arc<Policy>,
        mcp: Option<McpServer>,
        workdir: PathBuf,
    ) -> Self {
        let default = backends
            .first()
            .map(|b| b.id().to_string())
            .unwrap_or_default();
        Self {
            inner: Arc::new(Inner {
                backends,
                default_backend: RwLock::new(default),
                policy,
                mcp,
                workdir,
                narrator: RwLock::new(None),
                tasks: Mutex::default(),
                listeners: RwLock::default(),
                next: AtomicU64::new(1),
            }),
        }
    }

    /// The model that writes review narratives. Without one, the agent's own words are
    /// shown, marked as unchecked.
    pub fn set_narrator(&self, provider: Option<Arc<dyn ModelProvider>>) {
        *self.inner.narrator.write().unwrap() = provider;
    }

    pub fn set_default_backend(&self, id: &str) {
        *self.inner.default_backend.write().unwrap() = id.to_string();
    }

    pub fn backends(&self) -> Vec<BackendInfo> {
        self.inner
            .backends
            .iter()
            .map(|b| BackendInfo {
                id: b.id().into(),
                name: b.name().into(),
                available: b.available(),
            })
            .collect()
    }

    /// Calls `listener` for every event of every task.
    pub fn subscribe(&self, listener: impl Fn(TaskId, &TaskEvent) + Send + Sync + 'static) {
        self.inner
            .listeners
            .write()
            .unwrap()
            .push(Arc::new(listener));
    }

    fn task(&self, id: TaskId) -> Result<Arc<Task>, String> {
        self.inner
            .tasks
            .lock()
            .unwrap()
            .get(&id)
            .cloned()
            .ok_or_else(|| format!("no task {id}"))
    }

    /// Tasks visible to `who`: their own, in projects they can see.
    pub fn list(&self, who: &Principal) -> Vec<TaskInfo> {
        let mut out: Vec<TaskInfo> = self
            .inner
            .tasks
            .lock()
            .unwrap()
            .values()
            .filter(|t| t.principal.user == who.user)
            .map(|t| info(t))
            .collect();
        out.sort_by_key(|t| t.id);
        out
    }

    pub fn info(&self, who: &Principal, id: TaskId) -> Result<TaskInfo, String> {
        let t = self.owned(who, id)?;
        Ok(info(&t))
    }

    /// All events of a task so far, for a view that opens late.
    pub fn events(&self, who: &Principal, id: TaskId) -> Result<Vec<TaskEvent>, String> {
        Ok(self.owned(who, id)?.log.lock().unwrap().clone())
    }

    fn owned(&self, who: &Principal, id: TaskId) -> Result<Arc<Task>, String> {
        let t = self.task(id)?;
        if t.principal.user != who.user {
            return Err(format!("no task {id}"));
        }
        Ok(t)
    }

    pub fn start(&self, req: StartTask) -> Result<TaskId, String> {
        if req
            .project
            .role_of(&req.principal)
            .map_or(true, |r| !r.can_write())
        {
            return Err("you cannot start coding tasks in this project".into());
        }
        if permission::decide(
            &self.inner.policy,
            &req.principal,
            crate::event::ActionKind::Edit,
            None,
        ) == Decision::Deny
        {
            return Err("you are not allowed to start coding tasks".into());
        }
        let ctx = ProjectContext::of(&req.project);
        if ctx.repo.is_none() {
            return Err(format!("project \"{}\" has no repository", ctx.name));
        }
        let backend = req
            .backend
            .clone()
            .unwrap_or_else(|| self.inner.default_backend.read().unwrap().clone());
        let b = self.backend(&backend)?;
        if !b.available() {
            return Err(format!("{} is not installed", b.name()));
        }
        let id = self.inner.next.fetch_add(1, Ordering::Relaxed);
        let task = Arc::new(Task {
            id,
            principal: req.principal,
            project: req.project,
            ctx,
            goal: req.goal,
            backend: Mutex::new(backend),
            test_command: req.test_command,
            resume: req.resume,
            thread: req.thread,
            state: Mutex::new(TaskState::Starting),
            log: Mutex::default(),
            worktree: Mutex::default(),
            run: Mutex::default(),
            session: Mutex::default(),
            checkpoints: Mutex::default(),
            pending: Mutex::default(),
            mcp_token: Mutex::default(),
            driving: Mutex::new(true),
            switching: Default::default(),
            pull_request: Mutex::default(),
        });
        self.inner.tasks.lock().unwrap().insert(id, task.clone());
        self.emit(
            &task,
            TaskEvent::State {
                state: TaskState::Starting,
            },
        );
        let svc = self.clone();
        std::thread::spawn(move || {
            if let Err(e) = svc.launch(&task) {
                svc.fail(&task, e);
                return;
            }
            svc.drive(&task);
        });
        Ok(id)
    }

    fn backend(&self, id: &str) -> Result<Arc<dyn CodingBackend>, String> {
        self.inner
            .backends
            .iter()
            .find(|b| b.id() == id)
            .cloned()
            .ok_or_else(|| format!("unknown coding agent \"{id}\""))
    }

    fn launch(&self, task: &Arc<Task>) -> Result<(), String> {
        let repo = task.ctx.repo.clone().expect("checked in start");
        let wt = Worktree::create(&repo, &self.inner.workdir, task.id, &task.goal)?;
        task.checkpoints.lock().unwrap().push(wt.checkpoint()?);
        let cwd = wt.path.clone();
        *task.worktree.lock().unwrap() = Some(wt);
        let backend = task.backend.lock().unwrap().clone();
        self.start_agent(task, &backend, cwd, task.goal.clone(), task.resume.clone())
    }

    /// Starts `backend` in the task's worktree with `goal` as its first message.
    fn start_agent(
        &self,
        task: &Arc<Task>,
        backend: &str,
        cwd: PathBuf,
        goal: String,
        resume: Option<String>,
    ) -> Result<(), String> {
        if let (Some(server), Some(old)) = (&self.inner.mcp, task.mcp_token.lock().unwrap().take())
        {
            server.handler.close(&old);
        }
        let mcp = self.inner.mcp.as_ref().map(|server| {
            let sink = Arc::new(Sink {
                svc: Arc::downgrade(&self.inner),
                task: task.id,
            });
            let token = server.handler.open(McpSession {
                principal: task.principal.clone(),
                project: Some(task.project.clone()),
                conversation_id: format!("code-{}", task.id),
                thread: task.thread,
                approver: Arc::new(move |r| sink.permission(r)),
            });
            *task.mcp_token.lock().unwrap() = Some(token.clone());
            McpEndpoint {
                url: server.url().to_string(),
                token,
            }
        });
        let spec = RunSpec {
            cwd,
            goal,
            instructions: task.ctx.instructions.clone(),
            extra_dirs: task.ctx.extra_dirs.clone(),
            mcp,
            resume,
        };
        let sink: Arc<dyn RunSink> = Arc::new(Sink {
            svc: Arc::downgrade(&self.inner),
            task: task.id,
        });
        let run = self.backend(backend)?.start(spec, sink).map_err(|e| e.0)?;
        *task.run.lock().unwrap() = Some(run);
        *task.backend.lock().unwrap() = backend.to_string();
        self.emit(
            task,
            TaskEvent::Agent {
                backend: backend.to_string(),
            },
        );
        self.set_state(task, TaskState::Running);
        Ok(())
    }

    /// Hands the task to another coding agent: it starts its own session in the same
    /// worktree, with a summary of the conversation so far and `text` as the request.
    pub fn switch_agent(
        &self,
        who: &Principal,
        id: TaskId,
        backend: &str,
        text: &str,
    ) -> Result<(), String> {
        let task = self.owned(who, id)?;
        if *task.backend.lock().unwrap() == backend {
            return self.send(who, id, text);
        }
        let b = self.backend(backend)?;
        if !b.available() {
            return Err(format!("{} is not installed", b.name()));
        }
        let cwd = task
            .worktree
            .lock()
            .unwrap()
            .as_ref()
            .map(|w| w.path.clone())
            .ok_or("the task has no worktree yet")?;
        task.switching.store(true, Ordering::SeqCst);
        if let Some(run) = Self::current_run(&task) {
            run.cancel();
        }
        // Wait for the old driver to notice and stop.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while *task.driving.lock().unwrap() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        task.switching.store(false, Ordering::SeqCst);
        self.emit(&task, TaskEvent::UserMessage { text: text.into() });
        let goal = handoff(&task.goal, &task.log.lock().unwrap(), text);
        *task.session.lock().unwrap() = None;
        self.start_agent(&task, backend, cwd, goal, None)?;
        *task.driving.lock().unwrap() = true;
        let svc = self.clone();
        std::thread::spawn(move || svc.drive(&task));
        Ok(())
    }

    /// The task's full patch against its base, for the diff view.
    pub fn diff(&self, who: &Principal, id: TaskId) -> Result<String, String> {
        let task = self.owned(who, id)?;
        let wt = task.worktree.lock().unwrap().clone().ok_or("no worktree")?;
        wt.diff()
    }

    fn current_run(task: &Task) -> Option<Arc<dyn Run>> {
        task.run.lock().unwrap().clone()
    }

    /// Waits for the agent to stop, then checkpoints, tests and summarises. Runs on its
    /// own thread; at most one per task (`driving`).
    fn drive(&self, task: &Arc<Task>) {
        let Some(run) = Self::current_run(task) else {
            *task.driving.lock().unwrap() = false;
            return;
        };
        loop {
            let result = run.wait();
            if task.switching.load(Ordering::SeqCst) {
                *task.driving.lock().unwrap() = false;
                return;
            }
            let ended = matches!(
                state(task),
                TaskState::Cancelled | TaskState::Rejected | TaskState::Accepted
            );
            if !ended {
                match result {
                    Ok(text) => self.review(task, &text),
                    Err(e) => self.fail(task, e.0),
                }
            }
            let mut driving = task.driving.lock().unwrap();
            // A message sent meanwhile started another turn: collect that too.
            if !ended && run.busy() {
                drop(driving);
                self.set_state(task, TaskState::Running);
                continue;
            }
            *driving = false;
            return;
        }
    }

    fn review(&self, task: &Arc<Task>, agent_final: &str) {
        let Some(wt) = task.worktree.lock().unwrap().clone() else {
            return;
        };
        if let Ok(cp) = wt.checkpoint() {
            task.checkpoints.lock().unwrap().push(cp);
        }
        let tests = match task
            .test_command
            .clone()
            .or_else(|| worktree::detect_test_command(&wt.path))
        {
            Some(cmd) => {
                self.emit(
                    task,
                    TaskEvent::Test {
                        run: TestRun {
                            command: Some(cmd.clone()),
                            state: TestState::Running,
                            output_tail: String::new(),
                            seconds: 0,
                        },
                    },
                );
                let run = worktree::run_tests(&wt.path, &cmd);
                self.emit(task, TaskEvent::Test { run: run.clone() });
                run
            }
            None => TestRun::not_run(),
        };
        let summary = self.summarise(task, &wt, agent_final, tests);
        self.emit(
            task,
            TaskEvent::Finished {
                summary: Box::new(summary),
            },
        );
        self.set_state(task, TaskState::Review);
    }

    fn summarise(
        &self,
        task: &Task,
        wt: &Worktree,
        agent_final: &str,
        tests: TestRun,
    ) -> summary::RunSummary {
        let files = wt.changes().unwrap_or_default();
        let diff = wt.diff().unwrap_or_default();
        let facts = summary::facts(&wt.path, files, &diff, tests);
        let narrator = self.inner.narrator.read().unwrap().clone();
        let narrative = narrator.and_then(|p| {
            summary::narrate(p.as_ref(), &task.goal, &facts, &diff, agent_final).ok()
        });
        summary::cross_check(&task.goal, agent_final, facts, narrative)
    }

    fn fail(&self, task: &Arc<Task>, error: String) {
        if state(task) == TaskState::Cancelled {
            return;
        }
        self.emit(task, TaskEvent::Failed { error });
        self.set_state(task, TaskState::Failed);
    }

    /// Sends a follow-up message into the task's session.
    pub fn send(&self, who: &Principal, id: TaskId, text: &str) -> Result<(), String> {
        let task = self.owned(who, id)?;
        if matches!(
            state(&task),
            TaskState::Accepted | TaskState::Rejected | TaskState::Cancelled
        ) {
            return Err("this task has ended".into());
        }
        let run = Self::current_run(&task).ok_or("the agent is not running")?;
        self.emit(&task, TaskEvent::UserMessage { text: text.into() });
        run.send(text).map_err(|e| e.0)?;
        self.set_state(&task, TaskState::Running);
        let mut driving = task.driving.lock().unwrap();
        if !*driving {
            *driving = true;
            drop(driving);
            let svc = self.clone();
            std::thread::spawn(move || svc.drive(&task));
        }
        Ok(())
    }

    pub fn answer(
        &self,
        who: &Principal,
        id: TaskId,
        request: &str,
        answer: PermissionAnswer,
    ) -> Result<(), String> {
        let task = self.owned(who, id)?;
        let (req, tx) = task
            .pending
            .lock()
            .unwrap()
            .remove(request)
            .ok_or("this request was already answered")?;
        if answer == PermissionAnswer::AlwaysInProject {
            let project = task.project.id.to_string();
            self.inner.policy.set_override(
                task.principal.user.clone(),
                &permission::spec_for(req.kind).name,
                Some(&project),
                Decision::Allow,
            );
        }
        let _ = tx.send(answer);
        Ok(())
    }

    pub fn cancel(&self, who: &Principal, id: TaskId) -> Result<(), String> {
        let task = self.owned(who, id)?;
        self.set_state(&task, TaskState::Cancelled);
        self.stop_agent(&task);
        Ok(())
    }

    fn stop_agent(&self, task: &Task) {
        // Unblock waiting permission prompts first.
        for (_, (_, tx)) in task.pending.lock().unwrap().drain() {
            let _ = tx.send(PermissionAnswer::Deny);
        }
        if let Some(run) = Self::current_run(task) {
            run.cancel();
        }
        if let (Some(server), Some(token)) =
            (&self.inner.mcp, task.mcp_token.lock().unwrap().take())
        {
            server.handler.close(&token);
        }
    }

    /// Commits the work on the task branch and removes the worktree. Returns the branch.
    pub fn accept(
        &self,
        who: &Principal,
        id: TaskId,
        message: Option<&str>,
    ) -> Result<String, String> {
        let task = self.owned(who, id)?;
        self.ensure_reviewable(&task)?;
        let wt = task.worktree.lock().unwrap().clone().ok_or("no worktree")?;
        self.stop_agent(&task);
        wt.accept(message.unwrap_or(&task.goal))?;
        self.set_state(&task, TaskState::Accepted);
        Ok(wt.branch)
    }

    /// The branch, title and body for a pull request of an accepted task.
    pub fn pull_request_draft(
        &self,
        who: &Principal,
        id: TaskId,
    ) -> Result<PullRequestDraft, String> {
        let task = self.owned(who, id)?;
        if state(&task) != TaskState::Accepted {
            return Err("accept the changes first".into());
        }
        let wt = task.worktree.lock().unwrap().clone().ok_or("no branch")?;
        let summary = task.log.lock().unwrap().iter().rev().find_map(|e| match e {
            TaskEvent::Finished { summary } => Some(summary.clone()),
            _ => None,
        });
        Ok(PullRequestDraft {
            repo: wt.repo,
            branch: wt.branch,
            title: pull_request_title(&task.goal),
            body: pull_request_body(&task.goal, summary.as_deref()),
        })
    }

    /// Remembers the pull request opened for a task.
    pub fn set_pull_request(&self, who: &Principal, id: TaskId, url: &str) -> Result<(), String> {
        let task = self.owned(who, id)?;
        *task.pull_request.lock().unwrap() = Some(url.to_string());
        Ok(())
    }

    /// Discards the work: worktree and branch.
    pub fn reject(&self, who: &Principal, id: TaskId) -> Result<(), String> {
        let task = self.owned(who, id)?;
        if state(&task).is_active() {
            self.set_state(&task, TaskState::Cancelled);
        }
        self.stop_agent(&task);
        if let Some(wt) = task.worktree.lock().unwrap().take() {
            wt.discard()?;
        }
        self.set_state(&task, TaskState::Rejected);
        Ok(())
    }

    /// Rolls the files back to before the last turn and summarises again.
    pub fn undo(&self, who: &Principal, id: TaskId) -> Result<(), String> {
        let task = self.owned(who, id)?;
        self.ensure_reviewable(&task)?;
        let wt = task.worktree.lock().unwrap().clone().ok_or("no worktree")?;
        let target = {
            let mut cps = task.checkpoints.lock().unwrap();
            if cps.len() < 2 {
                return Err("nothing to undo".into());
            }
            cps.pop();
            cps.last().cloned().expect("at least one left")
        };
        wt.restore(&target)?;
        let summary = self.summarise(&task, &wt, "Rolled back the last turn.", TestRun::not_run());
        self.emit(
            &task,
            TaskEvent::Finished {
                summary: Box::new(summary),
            },
        );
        Ok(())
    }

    fn ensure_reviewable(&self, task: &Task) -> Result<(), String> {
        match state(task) {
            TaskState::Review | TaskState::Failed | TaskState::Cancelled => Ok(()),
            _ => Err("wait until the agent has stopped".into()),
        }
    }

    fn set_state(&self, task: &Task, s: TaskState) {
        {
            let mut cur = task.state.lock().unwrap();
            if *cur == s {
                return;
            }
            *cur = s;
        }
        self.emit(task, TaskEvent::State { state: s });
    }

    fn emit(&self, task: &Task, event: TaskEvent) {
        if let TaskEvent::Session { id } = &event {
            *task.session.lock().unwrap() = Some(id.clone());
        }
        // Text arrives in many small pieces; merge them in the log.
        {
            let mut log = task.log.lock().unwrap();
            match (log.last_mut(), &event) {
                (Some(TaskEvent::Text { text }), TaskEvent::Text { text: more }) => {
                    text.push_str(more)
                }
                _ => log.push(event.clone()),
            }
        }
        let listeners = self.inner.listeners.read().unwrap().clone();
        for l in listeners {
            l(task.id, &event);
        }
    }
}

/// The first message for an agent that takes over a task.
fn handoff(goal: &str, log: &[TaskEvent], request: &str) -> String {
    let mut history = String::new();
    for e in log {
        match e {
            TaskEvent::UserMessage { text } => history.push_str(&format!("[Person]\n{text}\n\n")),
            TaskEvent::Text { text } => history.push_str(&format!("[Previous agent]\n{text}\n\n")),
            _ => {}
        }
    }
    let skip = history.chars().count().saturating_sub(6000);
    let history: String = history.chars().skip(skip).collect();
    format!(
        "You take over a coding task from another agent. Its work so far is already in this \
worktree (see `git diff`).\n\n<task>\n{goal}\n</task>\n\n<conversation_so_far>\n{history}</conversation_so_far>\n\n{request}"
    )
}

fn state(task: &Task) -> TaskState {
    *task.state.lock().unwrap()
}

/// The first line of the request, short enough for a title.
fn pull_request_title(goal: &str) -> String {
    let line = goal
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("Changes");
    if line.chars().count() <= 72 {
        return line.to_string();
    }
    let cut: String = line.chars().take(71).collect();
    format!("{}…", cut.trim_end())
}

fn pull_request_body(goal: &str, summary: Option<&summary::RunSummary>) -> String {
    let mut body = String::new();
    if let Some(s) = summary {
        if !s.what_changed.trim().is_empty() {
            body.push_str(&format!("## What changed\n\n{}\n\n", s.what_changed.trim()));
        }
        if !s.why.trim().is_empty() {
            body.push_str(&format!("## Why\n\n{}\n\n", s.why.trim()));
        }
        if !s.risk_line.trim().is_empty() {
            body.push_str(&format!("## Risk\n\n{}\n\n", s.risk_line.trim()));
        }
    }
    body.push_str(&format!("## Request\n\n{}\n", goal.trim()));
    body
}

fn info(t: &Task) -> TaskInfo {
    let (branch, worktree) = match t.worktree.lock().unwrap().as_ref() {
        Some(w) => (Some(w.branch.clone()), Some(w.path.clone())),
        None => (None, None),
    };
    TaskInfo {
        id: t.id,
        goal: t.goal.clone(),
        backend: t.backend.lock().unwrap().clone(),
        project: t.project.id.0,
        project_name: t.project.name.clone(),
        state: state(t),
        branch,
        worktree,
        session: t.session.lock().unwrap().clone(),
        waiting: t
            .pending
            .lock()
            .unwrap()
            .values()
            .map(|(r, _)| r.clone())
            .collect(),
        pull_request: t.pull_request.lock().unwrap().clone(),
    }
}

/// The run's link back to the service.
struct Sink {
    svc: Weak<Inner>,
    task: TaskId,
}

impl Sink {
    fn with<R>(&self, f: impl FnOnce(&CodeService, Arc<Task>) -> R) -> Option<R> {
        let inner = self.svc.upgrade()?;
        let svc = CodeService { inner };
        let task = svc.task(self.task).ok()?;
        Some(f(&svc, task))
    }
}

impl RunSink for Sink {
    fn event(&self, event: TaskEvent) {
        self.with(|svc, task| svc.emit(&task, event));
    }

    fn permission(&self, request: PermissionRequest) -> PermissionAnswer {
        self.with(|svc, task| {
            if !state(&task).is_active() {
                return PermissionAnswer::Deny;
            }
            let project = task.project.id.to_string();
            let decision = permission::decide(
                &svc.inner.policy,
                &task.principal,
                request.kind,
                Some(&project),
            );
            let automatic = |answer| {
                svc.emit(
                    &task,
                    TaskEvent::PermissionAnswered {
                        id: request.id.clone(),
                        answer,
                        automatic: true,
                    },
                );
                answer
            };
            match decision {
                Decision::Allow => automatic(PermissionAnswer::AllowOnce),
                Decision::Deny => automatic(PermissionAnswer::Deny),
                Decision::Confirm => {
                    let (tx, rx) = channel();
                    task.pending
                        .lock()
                        .unwrap()
                        .insert(request.id.clone(), (request.clone(), tx));
                    svc.emit(
                        &task,
                        TaskEvent::Permission {
                            request: request.clone(),
                        },
                    );
                    svc.set_state(&task, TaskState::NeedsYou);
                    let answer = rx.recv().unwrap_or(PermissionAnswer::Deny);
                    svc.emit(
                        &task,
                        TaskEvent::PermissionAnswered {
                            id: request.id.clone(),
                            answer,
                            automatic: false,
                        },
                    );
                    if state(&task) == TaskState::NeedsYou
                        && task.pending.lock().unwrap().is_empty()
                    {
                        svc.set_state(&task, TaskState::Running);
                    }
                    answer
                }
            }
        })
        .unwrap_or(PermissionAnswer::Deny)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::BackendError;
    use crate::event::ActionKind;
    use clanky_agent::{Assurance, ProjectId, Role, Source, UserId};
    use std::path::Path;
    use std::time::{Duration, Instant};

    /// A scripted agent: writes a file, asks to run a command, then answers.
    struct FakeBackend;

    struct FakeRun {
        spec: RunSpec,
        sink: Arc<dyn RunSink>,
        /// Messages not yet worked on, and the number of turns done.
        turns: Mutex<(Vec<String>, usize)>,
    }

    impl FakeRun {
        fn turn(&self) -> Result<String, BackendError> {
            let (text, n) = {
                let mut t = self.turns.lock().unwrap();
                if t.0.is_empty() {
                    return Ok(String::new());
                }
                t.1 += 1;
                (t.0.remove(0), t.1)
            };
            std::fs::write(self.spec.cwd.join(format!("file{n}.txt")), &text).unwrap();
            self.sink.event(TaskEvent::Text {
                text: "Work".into(),
            });
            self.sink.event(TaskEvent::Text { text: "ing".into() });
            let answer = self.sink.permission(PermissionRequest {
                id: format!("p{n}"),
                tool: "Bash".into(),
                kind: ActionKind::Execute,
                title: "Bash: ls".into(),
                input: serde_json::json!({}),
            });
            Ok(format!("turn {n}: command {:?}", answer))
        }
    }

    impl Run for FakeRun {
        fn send(&self, text: &str) -> Result<(), BackendError> {
            self.turns.lock().unwrap().0.push(text.into());
            Ok(())
        }
        fn cancel(&self) {}
        fn wait(&self) -> Result<String, BackendError> {
            self.turn()
        }
        fn busy(&self) -> bool {
            !self.turns.lock().unwrap().0.is_empty()
        }
    }

    impl CodingBackend for FakeBackend {
        fn id(&self) -> &str {
            "fake"
        }
        fn name(&self) -> &str {
            "Fake"
        }
        fn available(&self) -> bool {
            true
        }
        fn start(
            &self,
            spec: RunSpec,
            sink: Arc<dyn RunSink>,
        ) -> Result<Arc<dyn Run>, BackendError> {
            let goal = spec.goal.clone();
            Ok(Arc::new(FakeRun {
                spec,
                sink,
                turns: Mutex::new((vec![goal], 0)),
            }))
        }
    }

    fn git(dir: &Path, args: &[&str]) {
        let ok = std::process::Command::new("git")
            .args(["-c", "user.name=T", "-c", "user.email=t@localhost"])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "git {args:?}");
    }

    fn setup() -> (CodeService, Principal, Project) {
        let root = std::env::temp_dir().join(format!(
            "clanky-svc-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let repo = root.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q"]);
        // Configure an identity so `accept` can commit with "the person's" identity.
        git(&repo, &["config", "user.name", "T"]);
        git(&repo, &["config", "user.email", "t@localhost"]);
        std::fs::write(repo.join("README.md"), "hi\n").unwrap();
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-q", "-m", "init"]);
        let svc = CodeService::new(
            vec![Arc::new(FakeBackend)],
            Arc::new(Policy::new()),
            None,
            root.join("work"),
        );
        let owner = Principal {
            user: UserId::new("owner"),
            role: Role::Owner,
            assurance: Assurance::Verified,
            display_name: "Rick".into(),
        };
        let project = Project {
            id: ProjectId(1),
            name: "Clanky".into(),
            description: String::new(),
            owner: owner.user.clone(),
            instructions: String::new(),
            sources: vec![Source::Repo {
                path: repo,
                remote: None,
            }],
            members: vec![],
            include_household: false,
            archived: false,
        };
        (svc, owner, project)
    }

    fn wait_for(svc: &CodeService, who: &Principal, id: TaskId, want: TaskState) -> TaskInfo {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let info = svc.info(who, id).unwrap();
            if info.state == want {
                return info;
            }
            assert!(
                Instant::now() < deadline,
                "stuck in {:?}, wanted {want:?}",
                info.state
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn runs_a_task_through_permission_review_follow_up_and_accept() {
        let (svc, owner, project) = setup();
        let seen = Arc::new(Mutex::new(vec![]));
        let s = seen.clone();
        svc.subscribe(move |_, e| s.lock().unwrap().push(e.clone()));
        let id = svc
            .start(StartTask {
                principal: owner.clone(),
                project: project.clone(),
                goal: "Add a file".into(),
                backend: None,
                test_command: Some("exit 0".into()),
                resume: None,
                thread: None,
            })
            .unwrap();

        // Execute needs a yes from the owner.
        let info = wait_for(&svc, &owner, id, TaskState::NeedsYou);
        assert_eq!(info.branch.as_deref(), Some("feat/task-1-add-a-file"));
        assert_eq!(info.waiting[0].title, "Bash: ls");
        svc.answer(&owner, id, "p1", PermissionAnswer::AlwaysInProject)
            .unwrap();
        wait_for(&svc, &owner, id, TaskState::Review);

        let events = svc.events(&owner, id).unwrap();
        assert!(
            events.contains(&TaskEvent::Text {
                text: "Working".into()
            }),
            "text is merged in the log"
        );
        let summary = events
            .iter()
            .find_map(|e| match e {
                TaskEvent::Finished { summary } => Some(summary.clone()),
                _ => None,
            })
            .unwrap();
        assert_eq!(summary.facts.files[0].path, "file1.txt");
        assert_eq!(summary.facts.tests.state, TestState::Passed);
        assert!(summary.unchecked_narrative);

        // The follow-up runs without asking: "always in this project".
        svc.send(&owner, id, "Add another").unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        while svc
            .events(&owner, id)
            .unwrap()
            .iter()
            .filter(|e| matches!(e, TaskEvent::Finished { .. }))
            .count()
            < 2
        {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        wait_for(&svc, &owner, id, TaskState::Review);
        assert!(svc
            .events(&owner, id)
            .unwrap()
            .contains(&TaskEvent::PermissionAnswered {
                id: "p2".into(),
                answer: PermissionAnswer::AllowOnce,
                automatic: true
            }));

        // Undo the second turn, then accept.
        svc.undo(&owner, id).unwrap();
        let wt = svc.info(&owner, id).unwrap().worktree.unwrap();
        assert!(!wt.join("file2.txt").exists());
        assert!(wt.join("file1.txt").exists());
        let branch = svc.accept(&owner, id, Some("Add a file")).unwrap();
        assert_eq!(branch, "feat/task-1-add-a-file");
        assert_eq!(svc.info(&owner, id).unwrap().state, TaskState::Accepted);
        assert!(!wt.exists());
        assert!(seen.lock().unwrap().len() > 5);
    }

    #[test]
    fn refuses_guests_other_users_and_projects_without_repo() {
        let (svc, owner, mut project) = setup();
        let start = |p: Principal, project: Project| {
            svc.start(StartTask {
                principal: p,
                project,
                goal: "x".into(),
                backend: None,
                test_command: None,
                resume: None,
                thread: None,
            })
        };
        assert!(start(Principal::guest(), project.clone()).is_err());
        let id = start(owner.clone(), project.clone()).unwrap();
        let other = Principal {
            user: UserId::new("someone"),
            ..owner.clone()
        };
        assert!(svc.info(&other, id).is_err());
        assert!(svc.list(&other).is_empty());
        svc.reject(&owner, id).unwrap();
        assert_eq!(svc.info(&owner, id).unwrap().state, TaskState::Rejected);
        project.sources.clear();
        assert!(start(owner, project).unwrap_err().contains("no repository"));
    }

    #[test]
    fn pull_request_title_and_body() {
        assert_eq!(
            pull_request_title("\n  Fix the export button\nMore detail"),
            "Fix the export button"
        );
        let long = "a".repeat(100);
        let title = pull_request_title(&long);
        assert_eq!(title.chars().count(), 72);
        assert!(title.ends_with('…'));
        assert_eq!(pull_request_body("Do it", None), "## Request\n\nDo it\n");
    }

    #[test]
    fn a_coding_thread_asks_for_permission_and_ends_ready_for_review() {
        use crate::thread_runner::CodingRunner;
        use clanky_agent::thread::{Runner, ThreadManager};
        use clanky_agent::{InMemoryStore, Limits, ProjectService, ThreadState};

        let (svc, owner, template) = setup();
        let projects = Arc::new(ProjectService::new(
            Arc::new(clanky_agent::project::InMemoryProjects::new()),
            Arc::new(InMemoryStore::new()),
        ));
        let project = projects.create(&owner, "Clanky").unwrap().id;
        projects
            .add_source(&owner, project, template.sources[0].clone())
            .unwrap();
        let threads = ThreadManager::new(projects.clone(), Limits::default());
        threads.set_runner(
            "coding",
            Arc::new(CodingRunner::new(svc.clone(), projects, &threads)),
        );
        let wait = |state: ThreadState| {
            let deadline = Instant::now() + Duration::from_secs(20);
            loop {
                let t = threads.list(&owner, project).pop().unwrap();
                if t.state == state {
                    return t;
                }
                assert!(Instant::now() < deadline, "stuck in {:?}", t.state);
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        let t = threads
            .spawn(
                &owner,
                project,
                "Add a file",
                "Add a file",
                Runner::Coding {
                    backend: "fake".into(),
                },
            )
            .unwrap();

        // The agent's permission request becomes a decision card.
        wait(ThreadState::Blocked);
        let card = threads.open_decisions(&owner, project).pop().unwrap();
        assert_eq!(card.thread, Some(t.id));
        assert!(card.question.ends_with("Bash: ls"));
        threads.answer(&owner, card.id, 0).unwrap();

        // Then it finishes and waits for review on its own branch.
        let done = wait(ThreadState::ReviewReady);
        let reply = done.result.unwrap();
        assert!(reply.contains("feat/task-"), "{reply}");
        let task = svc.list(&owner).pop().unwrap();
        assert_eq!(task.state, TaskState::Review);
    }
}
