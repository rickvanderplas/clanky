//! Threads: pieces of work inside a project that run in the background, each with its own
//! session, steered by Clanky as orchestrator in the project chat (ADR 0003, section 7).
//!
//! A thread acts for the person who started it and never gets more rights. Notes from the
//! orchestrator are a colleague's request, never the person's approval: only
//! [`ThreadManager::answer`], called for the person, settles a decision.

use crate::identity::{Principal, UserId};
use crate::project::{ProjectId, ProjectRole, ProjectService};
use crate::tool::{Effect, Tool, ToolContext, ToolError, ToolSpec};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Condvar, Mutex, RwLock, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ThreadId(pub u64);

impl fmt::Display for ThreadId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadState {
    /// Waiting for a free slot.
    Queued,
    Working,
    /// Waits for the person (shown as "Needs you").
    Blocked,
    /// Work is done and waits for review.
    ReviewReady,
    Done,
    Failed,
    Stopped,
}

impl ThreadState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Working => "working",
            Self::Blocked => "needs you",
            Self::ReviewReady => "ready for review",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Stopped => "stopped",
        }
    }
}

/// Who does the work of a thread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Runner {
    /// Clanky's own agent loop.
    Clanky,
    /// A coding agent (ADR 0002) in a worktree of the project's repository.
    Coding { backend: String },
}

impl Runner {
    fn key(&self) -> &str {
        match self {
            Self::Clanky => "clanky",
            Self::Coding { .. } => "coding",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Thread {
    pub id: ThreadId,
    pub project: ProjectId,
    /// The goal, in the person's words.
    pub title: String,
    /// The person the thread acts for.
    pub started_by: Principal,
    pub runner: Runner,
    pub state: ThreadState,
    /// Unix seconds of the last change.
    pub updated: u64,
    /// The last answer of the runner.
    pub result: Option<String>,
    /// The thread's own checklist, kept up to date by the thread (`thread_progress`).
    #[serde(default)]
    pub steps: Vec<Step>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepState {
    Todo,
    Now,
    Done,
}

/// One line of a thread's checklist.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub text: String,
    pub state: StepState,
}

/// Most lines a checklist keeps.
const MAX_STEPS: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "user", rename_all = "snake_case")]
pub enum Author {
    Person(UserId),
    Orchestrator,
    Thread,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadMessage {
    pub thread: ThreadId,
    pub author: Author,
    pub text: String,
    /// Unix seconds; 0 for messages saved before times were kept.
    #[serde(default)]
    pub at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionOption {
    pub label: String,
    pub consequence: String,
}

/// A question for the person: one question, two to four options, one recommended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decision {
    pub id: u64,
    /// The thread that asks; `None` when Clanky asks in the project chat.
    pub thread: Option<ThreadId>,
    pub project: ProjectId,
    /// Who must answer a question from the project chat; a thread's question is for the
    /// person the thread acts for.
    #[serde(default)]
    pub person: Option<UserId>,
    pub question: String,
    pub options: Vec<DecisionOption>,
    pub recommended: usize,
    /// Why the recommended option; may be empty.
    pub reason: String,
    pub answer: Option<usize>,
    /// Something waits on this answer mid-step (a yes for a tool call). Such a question
    /// is dropped when Clanky restarts, since nothing waits for it any more.
    #[serde(default)]
    pub waiting: bool,
    /// The exact thing asked about, such as a command; shown as code. May be empty.
    #[serde(default)]
    pub detail: String,
}

/// What answering a decision led to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answered {
    /// The thread got the answer and continues.
    Thread(Thread),
    /// Clanky asked in the project chat: `text` goes there as the person's message.
    Project { project: ProjectId, text: String },
    /// Something was waiting on the answer and carries on by itself.
    Resumed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThreadError {
    NotFound,
    NotAllowed,
    Invalid(String),
}

impl fmt::Display for ThreadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => f.write_str("thread not found"),
            Self::NotAllowed => f.write_str("not allowed"),
            Self::Invalid(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for ThreadError {}

/// Runs one step of a thread: gets everything that arrived since the last step and
/// returns the thread's reply. Runs on a worker thread.
pub trait ThreadRunner: Send + Sync {
    fn run(&self, thread: &Thread, input: &str) -> Result<String, String>;
}

/// Where threads, their messages and decisions are kept, so they survive a restart and
/// can sync (ADR 0004). Messages are only ever added.
pub trait ThreadStore: Send + Sync {
    fn put_thread(&self, thread: &Thread);
    fn add_message(&self, message: &ThreadMessage);
    fn put_decision(&self, decision: &Decision);
    /// Everything stored, messages in the order they were added.
    fn load_threads(&self) -> (Vec<Thread>, Vec<ThreadMessage>, Vec<Decision>);
    /// Adds a line to a project chat, as JSON.
    fn add_chat_line(&self, project: ProjectId, line: &Value);
    /// A project chat's lines, oldest first.
    fn chat_lines(&self, project: ProjectId) -> Vec<Value>;
    /// Removes a deleted project's threads, their messages and decisions, and its chat.
    fn remove_project(&self, project: ProjectId);
}

/// How many threads work at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub per_project: usize,
    pub total: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            per_project: 3,
            total: 4,
        }
    }
}

/// A state change worth telling the person about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadUpdate {
    pub thread: ThreadId,
    pub project: ProjectId,
    pub state: ThreadState,
    /// One short line, e.g. `"Fix login" is done: ...`.
    pub text: String,
}

#[derive(Default)]
struct State {
    threads: Vec<Thread>,
    messages: Vec<ThreadMessage>,
    decisions: Vec<Decision>,
    /// Input that arrived while the thread was not working.
    inbox: HashMap<ThreadId, Vec<String>>,
    /// Updates the orchestrator has not seen yet, per project.
    unseen: Vec<ThreadUpdate>,
    /// The person's message the orchestrator is answering, per project, so it can pass
    /// it on to a thread word for word.
    citable: HashMap<ProjectId, (UserId, String)>,
    /// What the store has, to save only what changed.
    saved_threads: HashMap<ThreadId, Thread>,
    saved_messages: usize,
    saved_decisions: HashMap<u64, Decision>,
}

type Listener = Arc<dyn Fn(&ThreadUpdate) + Send + Sync>;

/// The `ThreadManager` service provided by the `agent` module.
pub struct ThreadManager {
    me: Weak<ThreadManager>,
    state: Mutex<State>,
    /// Woken when a decision someone waits on is answered.
    answered: Condvar,
    runners: RwLock<HashMap<String, Arc<dyn ThreadRunner>>>,
    projects: Arc<ProjectService>,
    limits: Limits,
    listener: RwLock<Option<Listener>>,
    store: Option<Arc<dyn ThreadStore>>,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn first_line(text: &str) -> String {
    let line = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let mut short: String = line.trim().chars().take(160).collect();
    if line.trim().chars().count() > 160 {
        short.push('…');
    }
    short
}

impl ThreadManager {
    pub fn new(projects: Arc<ProjectService>, limits: Limits) -> Arc<Self> {
        Self::build(projects, limits, None)
    }

    /// A manager that keeps its threads in `store`. Threads that were working or queued
    /// when Clanky stopped come back stopped, and can be resumed with a message.
    pub fn with_store(
        projects: Arc<ProjectService>,
        limits: Limits,
        store: Arc<dyn ThreadStore>,
    ) -> Arc<Self> {
        let (threads, messages, decisions) = store.load_threads();
        let manager = Self::build(projects, limits, Some(store));
        {
            let mut st = manager.state.lock().unwrap();
            st.saved_threads = threads.iter().map(|t| (t.id, t.clone())).collect();
            st.saved_messages = messages.len();
            st.saved_decisions = decisions.iter().map(|d| (d.id, d.clone())).collect();
            st.threads = threads;
            st.messages = messages;
            // Nothing waits for these any more.
            st.decisions = decisions
                .into_iter()
                .filter(|d| !(d.waiting && d.answer.is_none()))
                .collect();
        }
        manager.stop_all_working();
        manager
    }

    fn build(
        projects: Arc<ProjectService>,
        limits: Limits,
        store: Option<Arc<dyn ThreadStore>>,
    ) -> Arc<Self> {
        Arc::new_cyclic(|me| Self {
            me: me.clone(),
            state: Mutex::default(),
            answered: Condvar::new(),
            runners: RwLock::default(),
            projects,
            limits,
            listener: RwLock::default(),
            store,
        })
    }

    /// Saves what changed since the last save.
    fn flush(&self, st: &mut State) {
        let Some(store) = &self.store else { return };
        for t in &st.threads {
            if st.saved_threads.get(&t.id) != Some(t) {
                store.put_thread(t);
            }
        }
        st.saved_threads = st.threads.iter().map(|t| (t.id, t.clone())).collect();
        for m in &st.messages[st.saved_messages.min(st.messages.len())..] {
            store.add_message(m);
        }
        st.saved_messages = st.messages.len();
        for d in &st.decisions {
            if st.saved_decisions.get(&d.id) != Some(d) {
                store.put_decision(d);
            }
        }
        st.saved_decisions = st.decisions.iter().map(|d| (d.id, d.clone())).collect();
    }

    /// Installs the runner for `Runner::Clanky` (`"clanky"`) or `Runner::Coding` (`"coding"`).
    pub fn set_runner(&self, key: &str, runner: Arc<dyn ThreadRunner>) {
        self.runners
            .write()
            .unwrap()
            .insert(key.to_string(), runner);
    }

    /// Called when a thread finishes, fails or needs the person.
    pub fn on_update(&self, listener: impl Fn(&ThreadUpdate) + Send + Sync + 'static) {
        *self.listener.write().unwrap() = Some(Arc::new(listener));
    }

    /// Starts a thread in `project` for `who`, who needs write access to the project.
    pub fn spawn(
        &self,
        who: &Principal,
        project: ProjectId,
        title: &str,
        goal: &str,
        runner: Runner,
    ) -> Result<Thread, ThreadError> {
        self.require(who, project, ProjectRole::can_write)?;
        let title = title.trim();
        if title.is_empty() || goal.trim().is_empty() {
            return Err(ThreadError::Invalid(
                "a thread needs a title and a goal".into(),
            ));
        }
        if !self.runners.read().unwrap().contains_key(runner.key()) {
            return Err(ThreadError::Invalid(format!(
                "no {} runner is available",
                runner.key()
            )));
        }
        let thread = {
            let mut st = self.state.lock().unwrap();
            let thread = Thread {
                id: ThreadId(crate::sync::new_id()),
                project,
                title: title.chars().take(120).collect(),
                started_by: who.clone(),
                runner,
                state: ThreadState::Queued,
                updated: now(),
                result: None,
                steps: Vec::new(),
            };
            st.threads.push(thread.clone());
            st.messages.push(ThreadMessage {
                thread: thread.id,
                author: Author::Orchestrator,
                text: goal.trim().to_string(),
                at: now(),
            });
            st.inbox
                .entry(thread.id)
                .or_default()
                .push(goal.trim().to_string());
            thread
        };
        self.schedule();
        Ok(self.get(thread.id).unwrap_or(thread))
    }

    /// Sends a message into a thread; reopens it when it had ended. `from_person` is
    /// false for the orchestrator's notes.
    pub fn message(
        &self,
        who: &Principal,
        id: ThreadId,
        text: &str,
        from_person: bool,
    ) -> Result<Thread, ThreadError> {
        let thread = self.readable(who, id)?;
        self.require(who, thread.project, ProjectRole::can_write)?;
        let text = text.trim();
        if text.is_empty() {
            return Err(ThreadError::Invalid("the message is empty".into()));
        }
        {
            let mut st = self.state.lock().unwrap();
            st.messages.push(ThreadMessage {
                thread: id,
                author: if from_person {
                    Author::Person(who.user.clone())
                } else {
                    Author::Orchestrator
                },
                text: text.to_string(),
                at: now(),
            });
            st.inbox.entry(id).or_default().push(text.to_string());
            if let Some(t) = st.threads.iter_mut().find(|t| t.id == id) {
                if t.state != ThreadState::Working {
                    t.state = ThreadState::Queued;
                    t.updated = now();
                }
            }
        }
        self.schedule();
        self.get(id).ok_or(ThreadError::NotFound)
    }

    /// Remembers the person's message the orchestrator answers now in `project`; `None`
    /// forgets it when the turn ends.
    pub fn set_citable(&self, project: ProjectId, message: Option<(&Principal, &str)>) {
        let mut st = self.state.lock().unwrap();
        match message {
            Some((who, text)) => {
                st.citable
                    .insert(project, (who.user.clone(), text.trim().to_string()));
            }
            None => {
                st.citable.remove(&project);
            }
        }
    }

    /// Passes the person's current message to a thread word for word, as theirs, then the
    /// orchestrator's note. Only the message the person actually wrote can be cited.
    pub fn forward(
        &self,
        who: &Principal,
        id: ThreadId,
        note: &str,
    ) -> Result<Thread, ThreadError> {
        let thread = self.readable(who, id)?;
        let quoted = {
            let st = self.state.lock().unwrap();
            st.citable
                .get(&thread.project)
                .filter(|(user, _)| *user == who.user)
                .map(|(_, text)| text.clone())
        }
        .ok_or_else(|| {
            ThreadError::Invalid("there is no message from the person to pass on".into())
        })?;
        self.message(who, id, &quoted, true)?;
        if note.trim().is_empty() {
            return self.get(id).ok_or(ThreadError::NotFound);
        }
        self.message(who, id, note, false)
    }

    /// Stops a thread. A step that is running finishes, but its result is ignored.
    pub fn stop(&self, who: &Principal, id: ThreadId) -> Result<Thread, ThreadError> {
        let thread = self.readable(who, id)?;
        self.require(who, thread.project, ProjectRole::can_write)?;
        {
            let mut st = self.state.lock().unwrap();
            st.inbox.remove(&id);
            if let Some(t) = st.threads.iter_mut().find(|t| t.id == id) {
                t.state = ThreadState::Stopped;
                t.updated = now();
            }
        }
        self.schedule();
        self.get(id).ok_or(ThreadError::NotFound)
    }

    /// Records the person's choice on a decision. A thread continues with it; an answer
    /// to Clanky's own question comes back for the project chat. Only the person the
    /// question is for may answer.
    pub fn answer(
        &self,
        who: &Principal,
        decision: u64,
        option: usize,
    ) -> Result<Answered, ThreadError> {
        let (d, label) = {
            let mut st = self.state.lock().unwrap();
            let d = st
                .decisions
                .iter()
                .find(|d| d.id == decision)
                .cloned()
                .ok_or(ThreadError::NotFound)?;
            let person = match d.thread {
                Some(id) => st
                    .threads
                    .iter()
                    .find(|t| t.id == id)
                    .map(|t| t.started_by.user.clone())
                    .ok_or(ThreadError::NotFound)?,
                None => d.person.clone().ok_or(ThreadError::NotFound)?,
            };
            if person != who.user || !who.is_verified() {
                return Err(ThreadError::NotAllowed);
            }
            if d.answer.is_some() {
                return Err(ThreadError::Invalid(
                    "this decision is already answered".into(),
                ));
            }
            let label = d
                .options
                .get(option)
                .ok_or_else(|| ThreadError::Invalid("no such option".into()))?
                .label
                .clone();
            if let Some(d) = st.decisions.iter_mut().find(|d| d.id == decision) {
                d.answer = Some(option);
            }
            self.flush(&mut st);
            (d, label)
        };
        if d.waiting {
            self.answered.notify_all();
            return Ok(Answered::Resumed);
        }
        match d.thread {
            Some(id) => self
                .message(who, id, &format!("The person chose: {label}."), true)
                .map(Answered::Thread),
            None => Ok(Answered::Project {
                project: d.project,
                text: format!("{} I chose: {label}.", d.question),
            }),
        }
    }

    /// Clanky asks the person in the project chat (`project_ask`). Needs write access.
    pub fn ask_in_project(
        &self,
        who: &Principal,
        project: ProjectId,
        question: &str,
        options: Vec<DecisionOption>,
        recommended: usize,
        reason: &str,
    ) -> Result<Decision, ThreadError> {
        self.require(who, project, ProjectRole::can_write)?;
        self.add_decision(
            None,
            project,
            Some(who.user.clone()),
            question,
            options,
            recommended,
            reason,
            false,
        )
    }

    /// Asks the person and waits for the answer, for something paused mid-step: a yes
    /// for a tool call. With a thread, the card is the thread's and the thread shows
    /// "needs you" meanwhile; without one, Clanky asks `person` in the project chat.
    /// `None` when the thread was stopped or nobody answered within `patience`; the card
    /// is then withdrawn.
    #[allow(clippy::too_many_arguments)]
    pub fn ask_and_wait(
        &self,
        thread: Option<ThreadId>,
        project: ProjectId,
        person: &UserId,
        question: &str,
        detail: &str,
        options: Vec<DecisionOption>,
        recommended: usize,
        patience: Duration,
    ) -> Option<usize> {
        let person = thread.is_none().then(|| person.clone());
        let d = self
            .add_decision(
                thread,
                project,
                person,
                question,
                options,
                recommended,
                "",
                true,
            )
            .ok()?;
        if !detail.is_empty() {
            let mut st = self.state.lock().unwrap();
            if let Some(x) = st.decisions.iter_mut().find(|x| x.id == d.id) {
                x.detail = detail.chars().take(4000).collect();
            }
            self.flush(&mut st);
        }
        if let Some(id) = thread {
            self.set_waiting(id, true, &d.question);
        }
        let deadline = Instant::now() + patience;
        let mut st = self.state.lock().unwrap();
        let answer = loop {
            if let Some(a) = st
                .decisions
                .iter()
                .find(|x| x.id == d.id)
                .and_then(|x| x.answer)
            {
                break Some(a);
            }
            let stopped = thread.is_some_and(|id| {
                st.threads
                    .iter()
                    .find(|t| t.id == id)
                    .map_or(true, |t| t.state == ThreadState::Stopped)
            });
            let now = Instant::now();
            if stopped || now >= deadline {
                break None;
            }
            let wait = (deadline - now).min(Duration::from_millis(500));
            st = self.answered.wait_timeout(st, wait).unwrap().0;
        };
        if answer.is_none() {
            st.decisions.retain(|x| x.id != d.id);
        }
        self.flush(&mut st);
        drop(st);
        if let Some(id) = thread {
            self.set_waiting(id, false, &d.question);
        }
        answer
    }

    /// A working thread shows "needs you" while it waits on a card, and works again after.
    fn set_waiting(&self, id: ThreadId, waiting: bool, question: &str) {
        let update = {
            let mut st = self.state.lock().unwrap();
            let (from, to) = if waiting {
                (ThreadState::Working, ThreadState::Blocked)
            } else {
                (ThreadState::Blocked, ThreadState::Working)
            };
            let Some(t) = st
                .threads
                .iter_mut()
                .find(|t| t.id == id && t.state == from)
            else {
                return;
            };
            t.state = to;
            t.updated = now();
            let update = waiting.then(|| ThreadUpdate {
                thread: id,
                project: t.project,
                state: to,
                text: format!("\"{}\" needs you: {}", t.title, first_line(question)),
            });
            if let Some(u) = &update {
                st.unseen.push(u.clone());
            }
            self.flush(&mut st);
            update
        };
        if let Some(u) = update {
            let listener = self.listener.read().unwrap().clone();
            if let Some(l) = listener {
                l(&u);
            }
        }
    }

    /// Threads of a project, most recently changed first.
    pub fn list(&self, who: &Principal, project: ProjectId) -> Vec<Thread> {
        if self.require(who, project, |_| true).is_err() {
            return Vec::new();
        }
        let st = self.state.lock().unwrap();
        let mut list: Vec<Thread> = st
            .threads
            .iter()
            .filter(|t| t.project == project)
            .cloned()
            .collect();
        list.sort_by_key(|t| std::cmp::Reverse((t.updated, t.id)));
        list
    }

    /// A thread and its messages, oldest first.
    pub fn read(
        &self,
        who: &Principal,
        id: ThreadId,
    ) -> Result<(Thread, Vec<ThreadMessage>), ThreadError> {
        let thread = self.readable(who, id)?;
        let st = self.state.lock().unwrap();
        let messages = st
            .messages
            .iter()
            .filter(|m| m.thread == id)
            .cloned()
            .collect();
        Ok((thread, messages))
    }

    /// Unanswered decisions of a project.
    pub fn open_decisions(&self, who: &Principal, project: ProjectId) -> Vec<Decision> {
        if self.require(who, project, |_| true).is_err() {
            return Vec::new();
        }
        let st = self.state.lock().unwrap();
        st.decisions
            .iter()
            .filter(|d| d.project == project && d.answer.is_none())
            .cloned()
            .collect()
    }

    /// Working and queued threads: `(working in project, queued in project, limit)`.
    pub fn load(&self, project: ProjectId) -> (usize, usize, usize) {
        let st = self.state.lock().unwrap();
        let count = |s: ThreadState| {
            st.threads
                .iter()
                .filter(|t| t.project == project && t.state == s)
                .count()
        };
        (
            count(ThreadState::Working),
            count(ThreadState::Queued),
            self.limits.per_project,
        )
    }

    /// Updates since the orchestrator last asked, for its next turn in the project chat.
    pub fn take_updates(&self, project: ProjectId) -> Vec<ThreadUpdate> {
        let mut st = self.state.lock().unwrap();
        let (mine, rest) = std::mem::take(&mut st.unseen)
            .into_iter()
            .partition(|u| u.project == project);
        st.unseen = rest;
        mine
    }

    /// Called by a thread's runner (through `thread_ask`): asks the person a question.
    /// The thread becomes "needs you" when its current step ends.
    pub fn ask(
        &self,
        thread: ThreadId,
        question: &str,
        options: Vec<DecisionOption>,
        recommended: usize,
        reason: &str,
    ) -> Result<Decision, ThreadError> {
        let project = self
            .state
            .lock()
            .unwrap()
            .threads
            .iter()
            .find(|t| t.id == thread)
            .map(|t| t.project)
            .ok_or(ThreadError::NotFound)?;
        self.add_decision(
            Some(thread),
            project,
            None,
            question,
            options,
            recommended,
            reason,
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn add_decision(
        &self,
        thread: Option<ThreadId>,
        project: ProjectId,
        person: Option<UserId>,
        question: &str,
        options: Vec<DecisionOption>,
        recommended: usize,
        reason: &str,
        waiting: bool,
    ) -> Result<Decision, ThreadError> {
        if question.trim().is_empty() || !(2..=4).contains(&options.len()) {
            return Err(ThreadError::Invalid(
                "a decision has a question and 2 to 4 options".into(),
            ));
        }
        if recommended >= options.len() {
            return Err(ThreadError::Invalid("recommended is not an option".into()));
        }
        let mut st = self.state.lock().unwrap();
        let decision = Decision {
            id: crate::sync::new_id(),
            thread,
            project,
            person,
            question: question.trim().to_string(),
            options,
            recommended,
            reason: reason.trim().to_string(),
            answer: None,
            waiting,
            detail: String::new(),
        };
        st.decisions.push(decision.clone());
        self.flush(&mut st);
        Ok(decision)
    }

    /// Renames a thread for the person; needs write access to the project.
    pub fn rename(
        &self,
        who: &Principal,
        id: ThreadId,
        title: &str,
    ) -> Result<Thread, ThreadError> {
        let thread = self.readable(who, id)?;
        self.require(who, thread.project, ProjectRole::can_write)?;
        self.retitle(id, title)
    }

    /// Renames a thread from inside it, or for the orchestrator.
    fn retitle(&self, id: ThreadId, title: &str) -> Result<Thread, ThreadError> {
        let title = title.trim();
        if title.is_empty() {
            return Err(ThreadError::Invalid("a thread needs a title".into()));
        }
        {
            let mut st = self.state.lock().unwrap();
            let t = st
                .threads
                .iter_mut()
                .find(|t| t.id == id)
                .ok_or(ThreadError::NotFound)?;
            t.title = title.chars().take(120).collect();
            t.updated = now();
            self.flush(&mut st);
        }
        self.get(id).ok_or(ThreadError::NotFound)
    }

    /// Replaces a thread's checklist; called from inside the thread.
    pub fn set_steps(&self, id: ThreadId, steps: Vec<Step>) -> Result<Thread, ThreadError> {
        let steps: Vec<Step> = steps
            .into_iter()
            .filter(|s| !s.text.trim().is_empty())
            .take(MAX_STEPS)
            .map(|s| Step {
                text: s.text.trim().chars().take(200).collect(),
                state: s.state,
            })
            .collect();
        {
            let mut st = self.state.lock().unwrap();
            let t = st
                .threads
                .iter_mut()
                .find(|t| t.id == id)
                .ok_or(ThreadError::NotFound)?;
            t.steps = steps;
            t.updated = now();
            self.flush(&mut st);
        }
        self.get(id).ok_or(ThreadError::NotFound)
    }

    /// Stops every working or queued thread in a project, when it is archived.
    pub fn stop_project(&self, project: ProjectId) {
        {
            let mut st = self.state.lock().unwrap();
            for t in st.threads.iter_mut().filter(|t| {
                t.project == project
                    && matches!(t.state, ThreadState::Working | ThreadState::Queued)
            }) {
                t.state = ThreadState::Stopped;
                t.updated = now();
            }
        }
        self.schedule();
    }

    /// Threads working or queued in a project.
    pub fn running(&self, project: ProjectId) -> usize {
        let st = self.state.lock().unwrap();
        st.threads
            .iter()
            .filter(|t| {
                t.project == project
                    && matches!(t.state, ThreadState::Working | ThreadState::Queued)
            })
            .count()
    }

    /// Forgets a project's threads, decisions and chat, when the project is deleted.
    /// A step that is running finishes, but its result is dropped.
    pub fn remove_project(&self, project: ProjectId) {
        {
            let mut st = self.state.lock().unwrap();
            let gone: Vec<ThreadId> = st
                .threads
                .iter()
                .filter(|t| t.project == project)
                .map(|t| t.id)
                .collect();
            st.threads.retain(|t| t.project != project);
            st.messages.retain(|m| !gone.contains(&m.thread));
            st.decisions.retain(|d| d.project != project);
            st.unseen.retain(|u| u.project != project);
            for id in &gone {
                st.inbox.remove(id);
                st.saved_threads.remove(id);
            }
            st.saved_messages = st.messages.len();
            st.saved_decisions.retain(|_, d| d.project != project);
        }
        if let Some(store) = &self.store {
            store.remove_project(project);
        }
        self.schedule();
    }

    /// After a restart nothing runs: working threads become stopped and can be resumed
    /// with a message.
    pub fn stop_all_working(&self) {
        let mut st = self.state.lock().unwrap();
        for t in st
            .threads
            .iter_mut()
            .filter(|t| matches!(t.state, ThreadState::Working | ThreadState::Queued))
        {
            t.state = ThreadState::Stopped;
        }
        self.flush(&mut st);
    }

    /// A thread by id, without access checks; for names in owner-only views.
    pub fn get(&self, id: ThreadId) -> Option<Thread> {
        let st = self.state.lock().unwrap();
        st.threads.iter().find(|t| t.id == id).cloned()
    }

    fn readable(&self, who: &Principal, id: ThreadId) -> Result<Thread, ThreadError> {
        let thread = self.get(id).ok_or(ThreadError::NotFound)?;
        self.require(who, thread.project, |_| true)
            .map_err(|_| ThreadError::NotFound)?;
        Ok(thread)
    }

    fn require(
        &self,
        who: &Principal,
        project: ProjectId,
        allowed: impl Fn(ProjectRole) -> bool,
    ) -> Result<(), ThreadError> {
        let p = self
            .projects
            .get(who, project)
            .map_err(|_| ThreadError::NotFound)?;
        match p.role_of(who) {
            Some(role) if allowed(role) => Ok(()),
            _ => Err(ThreadError::NotAllowed),
        }
    }

    /// Starts queued threads that have input, within the limits.
    fn schedule(&self) {
        let Some(me) = self.me.upgrade() else { return };
        let mut starts = Vec::new();
        {
            let mut st = self.state.lock().unwrap();
            let mut total = st
                .threads
                .iter()
                .filter(|t| t.state == ThreadState::Working)
                .count();
            let mut order: Vec<usize> = (0..st.threads.len())
                .filter(|&i| st.threads[i].state == ThreadState::Queued)
                .collect();
            order.sort_by_key(|&i| (st.threads[i].updated, st.threads[i].id));
            for i in order {
                if total >= self.limits.total {
                    break;
                }
                let project = st.threads[i].project;
                let in_project = st
                    .threads
                    .iter()
                    .filter(|t| t.project == project && t.state == ThreadState::Working)
                    .count();
                if in_project >= self.limits.per_project {
                    continue;
                }
                let id = st.threads[i].id;
                let input = st.inbox.remove(&id).unwrap_or_default();
                if input.is_empty() {
                    continue;
                }
                st.threads[i].state = ThreadState::Working;
                st.threads[i].updated = now();
                total += 1;
                starts.push((st.threads[i].clone(), input.join("\n\n")));
            }
            self.flush(&mut st);
        }
        for (thread, input) in starts {
            let runner = self
                .runners
                .read()
                .unwrap()
                .get(thread.runner.key())
                .cloned();
            let me = me.clone();
            std::thread::spawn(move || {
                let result = match runner {
                    Some(r) => std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        r.run(&thread, &input)
                    }))
                    .unwrap_or_else(|_| Err("the runner crashed".into())),
                    None => Err("no runner is available".into()),
                };
                me.finish(thread.id, result);
            });
        }
    }

    fn finish(&self, id: ThreadId, result: Result<String, String>) {
        let update = {
            let mut st = self.state.lock().unwrap();
            let waiting = st
                .decisions
                .iter()
                .find(|d| d.thread == Some(id) && d.answer.is_none())
                .map(|d| d.question.clone());
            let has_input = st.inbox.get(&id).is_some_and(|i| !i.is_empty());
            let Some(t) = st.threads.iter_mut().find(|t| t.id == id) else {
                return;
            };
            if t.state != ThreadState::Working {
                // Stopped meanwhile: drop the result.
                self.flush(&mut st);
                drop(st);
                self.schedule();
                return;
            }
            let (state, text) = match &result {
                Ok(_) if has_input => (ThreadState::Queued, None),
                Ok(_) if waiting.is_some() => (
                    ThreadState::Blocked,
                    Some(format!("needs you: {}", waiting.unwrap_or_default())),
                ),
                Ok(reply) => {
                    let state = match t.runner {
                        Runner::Clanky => ThreadState::Done,
                        Runner::Coding { .. } => ThreadState::ReviewReady,
                    };
                    (
                        state,
                        Some(format!("is {}: {}", state.label(), first_line(reply))),
                    )
                }
                Err(e) => (
                    ThreadState::Failed,
                    Some(format!("failed: {}", first_line(e))),
                ),
            };
            t.state = state;
            t.updated = now();
            if let Ok(reply) = &result {
                t.result = Some(reply.clone());
            }
            let (project, title) = (t.project, t.title.clone());
            if let Ok(reply) = &result {
                if !reply.trim().is_empty() {
                    st.messages.push(ThreadMessage {
                        thread: id,
                        author: Author::Thread,
                        text: reply.clone(),
                        at: now(),
                    });
                }
            }
            let update = text.map(|text| ThreadUpdate {
                thread: id,
                project,
                state,
                text: format!("\"{title}\" {text}"),
            });
            if let Some(u) = &update {
                st.unseen.push(u.clone());
            }
            self.flush(&mut st);
            update
        };
        if let Some(u) = update {
            let listener = self.listener.read().unwrap().clone();
            if let Some(l) = listener {
                l(&u);
            }
        }
        self.schedule();
    }
}

// ---------------------------------------------------------------------------------------
// Tools

fn spec(name: &str, description: &str, effect: Effect, schema: Value) -> ToolSpec {
    ToolSpec {
        name: name.into(),
        description: description.into(),
        input_schema: schema,
        effect,
    }
}

fn thread_arg(input: &Value) -> Result<ThreadId, ToolError> {
    input["id"]
        .as_u64()
        .map(ThreadId)
        .ok_or_else(|| "missing \"id\"".into())
}

enum Action {
    Spawn,
    Message,
    List,
    Read,
    Stop,
    Ask,
    Progress,
    Rename,
    ProjectAsk,
}

/// One of the thread tools; see [`tools`].
pub struct ThreadTool {
    threads: Arc<ThreadManager>,
    action: Action,
    spec: ToolSpec,
}

/// Orchestrator tools for the project chat (`thread_spawn`, `thread_message`,
/// `thread_list`, `thread_read`, `thread_stop`), `thread_ask` and `thread_progress` for
/// threads themselves, and `thread_rename` for both.
pub fn tools(threads: Arc<ThreadManager>) -> Vec<ThreadTool> {
    let id_schema = json!({
        "type": "object",
        "properties": {"id": {"type": "integer"}},
        "required": ["id"]
    });
    let ask_schema = ask_schema();
    let t = |action, spec| ThreadTool {
        threads: threads.clone(),
        action,
        spec,
    };
    vec![
        t(
            Action::Spawn,
            spec(
                "thread_spawn",
                "Start a thread in the open project for work that takes several steps or can \
                 run in parallel. Answer small things yourself, and send follow-ups to the \
                 thread that owns the work instead. Work on the project's repository runs on \
                 a coding agent in its own worktree: set runner to \"coding\".",
                Effect::Write,
                json!({
                    "type": "object",
                    "properties": {
                        "title": {"type": "string", "description": "The goal in the person's words"},
                        "goal": {"type": "string", "description": "What the thread should do"},
                        "runner": {
                            "type": "string",
                            "enum": ["clanky", "coding"],
                            "description": "Who does the work; clanky when left out"
                        },
                        "agent": {
                            "type": "string",
                            "description": "For coding: claude-code, codex or goose; the person's default when left out"
                        }
                    },
                    "required": ["title", "goal"]
                }),
            ),
        ),
        t(
            Action::Message,
            spec(
                "thread_message",
                "Send a note to a thread; reopens it if it had ended. Set cite_person when \
                 passing on what the person just asked, so the thread gets their own words.",
                Effect::Write,
                json!({
                    "type": "object",
                    "properties": {
                        "id": {"type": "integer"},
                        "text": {"type": "string", "description": "Your note; may be empty when citing"},
                        "cite_person": {"type": "boolean"}
                    },
                    "required": ["id", "text"]
                }),
            ),
        ),
        t(
            Action::List,
            spec(
                "thread_list",
                "List the threads of the open project with their state.",
                Effect::Read,
                json!({"type": "object", "properties": {}}),
            ),
        ),
        t(
            Action::Read,
            spec(
                "thread_read",
                "Read a thread's messages.",
                Effect::Read,
                id_schema.clone(),
            ),
        ),
        t(
            Action::Stop,
            spec("thread_stop", "Stop a thread.", Effect::Write, id_schema),
        ),
        t(
            Action::Ask,
            spec(
                "thread_ask",
                "Inside a thread: ask the person to decide. One question, 2 to 4 options, \
                 one recommended. Keep working on the recommended option if it can be undone.",
                Effect::Read,
                ask_schema.clone(),
            ),
        ),
        t(
            Action::ProjectAsk,
            spec(
                "project_ask",
                "In the project chat: put a decision card in front of the person when a choice \
                 changes their goal or can't be undone. One question, 2 to 4 options, one \
                 recommended. Their choice arrives as their next message. Don't repeat the \
                 question in your reply.",
                Effect::Read,
                ask_schema,
            ),
        ),
        t(
            Action::Progress,
            spec(
                "thread_progress",
                "Inside a thread: show your checklist to the person. Post it when you start \
                 and send the whole list again as each step changes. List only your own \
                 steps, in order; at most one is \"now\".",
                Effect::Read,
                json!({
                    "type": "object",
                    "properties": {
                        "steps": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "text": {"type": "string"},
                                    "state": {"type": "string", "enum": ["todo", "now", "done"]}
                                },
                                "required": ["text", "state"]
                            }
                        }
                    },
                    "required": ["steps"]
                }),
            ),
        ),
        t(
            Action::Rename,
            spec(
                "thread_rename",
                "Rename a thread when its goal changed: three to six words that lead with the \
                 goal's verb. Inside a thread, leave out \"id\" to rename your own.",
                Effect::Read,
                json!({
                    "type": "object",
                    "properties": {"id": {"type": "integer"}, "title": {"type": "string"}},
                    "required": ["title"]
                }),
            ),
        ),
    ]
}

fn ask_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "question": {"type": "string"},
            "options": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "label": {"type": "string"},
                        "consequence": {"type": "string"}
                    },
                    "required": ["label", "consequence"]
                }
            },
            "recommended": {"type": "integer"},
            "reason": {"type": "string", "description": "Why you recommend it"}
        },
        "required": ["question", "options", "recommended"]
    })
}

impl Tool for ThreadTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn call(&self, ctx: &ToolContext, input: Value) -> Result<String, ToolError> {
        let fail = |e: ThreadError| ToolError(e.to_string());
        if let Action::Ask = self.action {
            let thread = ctx.thread.ok_or("thread_ask only works inside a thread")?;
            let options: Vec<DecisionOption> =
                serde_json::from_value(input["options"].clone()).map_err(|e| e.to_string())?;
            let recommended = input["recommended"].as_u64().unwrap_or(0) as usize;
            self.threads
                .ask(
                    thread,
                    input["question"].as_str().unwrap_or_default(),
                    options,
                    recommended,
                    input["reason"].as_str().unwrap_or_default(),
                )
                .map_err(fail)?;
            return Ok("Asked. The person's answer arrives as a message.".into());
        }
        if let Action::Progress = self.action {
            let thread = ctx
                .thread
                .ok_or("thread_progress only works inside a thread")?;
            let steps: Vec<Step> =
                serde_json::from_value(input["steps"].clone()).map_err(|e| e.to_string())?;
            let t = self.threads.set_steps(thread, steps).map_err(fail)?;
            let done = t
                .steps
                .iter()
                .filter(|s| s.state == StepState::Done)
                .count();
            return Ok(format!(
                "Checklist shown: {done} of {} done.",
                t.steps.len()
            ));
        }
        if let Action::Rename = self.action {
            let title = input["title"].as_str().ok_or("missing \"title\"")?;
            let t = match (ctx.thread, input["id"].as_u64()) {
                (Some(own), None) => self.threads.retitle(own, title).map_err(fail)?,
                (Some(own), Some(id)) if id == own.0 => {
                    self.threads.retitle(own, title).map_err(fail)?
                }
                (Some(_), Some(_)) => return Err("threads can only rename themselves".into()),
                (None, Some(id)) => self
                    .threads
                    .rename(ctx.principal, ThreadId(id), title)
                    .map_err(fail)?,
                (None, None) => return Err("missing \"id\"".into()),
            };
            return Ok(format!("Renamed to \"{}\".", t.title));
        }
        if ctx.thread.is_some() {
            return Err("threads cannot manage other threads".into());
        }
        if let Action::ProjectAsk = self.action {
            let project = ctx.project.ok_or("project_ask needs an open project")?;
            let options: Vec<DecisionOption> =
                serde_json::from_value(input["options"].clone()).map_err(|e| e.to_string())?;
            self.threads
                .ask_in_project(
                    ctx.principal,
                    project.id,
                    input["question"].as_str().unwrap_or_default(),
                    options,
                    input["recommended"].as_u64().unwrap_or(0) as usize,
                    input["reason"].as_str().unwrap_or_default(),
                )
                .map_err(fail)?;
            return Ok(
                "The card is in front of the person. Their choice arrives as their \
                       next message."
                    .into(),
            );
        }
        let project = ctx
            .project
            .map(|p| p.id)
            .ok_or("threads need an open project")?;
        let who = ctx.principal;
        let m = &self.threads;
        match self.action {
            Action::Spawn => {
                let t = m
                    .spawn(
                        who,
                        project,
                        input["title"].as_str().ok_or("missing \"title\"")?,
                        input["goal"].as_str().ok_or("missing \"goal\"")?,
                        match input["runner"].as_str() {
                            Some("coding") => Runner::Coding {
                                backend: input["agent"].as_str().unwrap_or_default().to_string(),
                            },
                            _ => Runner::Clanky,
                        },
                    )
                    .map_err(fail)?;
                Ok(format!(
                    "Started thread {} \"{}\" ({}).",
                    t.id,
                    t.title,
                    t.state.label()
                ))
            }
            Action::Message => {
                let id = thread_arg(&input)?;
                let text = input["text"].as_str().ok_or("missing \"text\"")?;
                let t = if input["cite_person"].as_bool().unwrap_or(false) {
                    m.forward(who, id, text)
                } else {
                    m.message(who, id, text, false)
                }
                .map_err(fail)?;
                Ok(format!("Sent to thread {} ({}).", t.id, t.state.label()))
            }
            Action::List => {
                let list = m.list(who, project);
                if list.is_empty() {
                    return Ok("No threads.".into());
                }
                Ok(list
                    .iter()
                    .map(|t| format!("- {} \"{}\": {}", t.id, t.title, t.state.label()))
                    .collect::<Vec<_>>()
                    .join("\n"))
            }
            Action::Read => {
                let (t, messages) = m.read(who, thread_arg(&input)?).map_err(fail)?;
                let mut out = format!("Thread {} \"{}\": {}", t.id, t.title, t.state.label());
                if !t.steps.is_empty() {
                    let done = t
                        .steps
                        .iter()
                        .filter(|s| s.state == StepState::Done)
                        .count();
                    out.push_str(&format!("\nChecklist: {done} of {} done", t.steps.len()));
                    if let Some(now) = t.steps.iter().find(|s| s.state == StepState::Now) {
                        out.push_str(&format!("; now: {}", now.text));
                    }
                }
                for msg in messages {
                    let who = match msg.author {
                        Author::Person(_) => "person",
                        Author::Orchestrator => "you",
                        Author::Thread => "thread",
                    };
                    out.push_str(&format!("\n[{who}] {}", msg.text));
                }
                Ok(out)
            }
            Action::Stop => {
                let t = m.stop(who, thread_arg(&input)?).map_err(fail)?;
                Ok(format!("Thread {} stopped.", t.id))
            }
            Action::Ask | Action::Progress | Action::Rename | Action::ProjectAsk => {
                unreachable!()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::{Assurance, Role};
    use crate::memory::InMemoryStore;
    use crate::project::InMemoryProjects;
    use std::time::{Duration, Instant};

    fn p(id: &str) -> Principal {
        Principal {
            user: UserId::new(id),
            role: Role::Owner,
            assurance: Assurance::Verified,
            display_name: id.into(),
        }
    }

    /// Echoes its input; blocks while `hold` is set.
    struct Echo {
        hold: Arc<Mutex<bool>>,
        ask: Option<Arc<ThreadManager>>,
    }

    impl ThreadRunner for Echo {
        fn run(&self, thread: &Thread, input: &str) -> Result<String, String> {
            while *self.hold.lock().unwrap() {
                std::thread::sleep(Duration::from_millis(5));
            }
            if input.contains("fail") {
                return Err("it broke".into());
            }
            if let (Some(m), true) = (&self.ask, input.contains("ask")) {
                m.ask(
                    thread.id,
                    "Which colour?",
                    vec![
                        DecisionOption {
                            label: "Copper".into(),
                            consequence: "Warm".into(),
                        },
                        DecisionOption {
                            label: "Grey".into(),
                            consequence: "Calm".into(),
                        },
                    ],
                    0,
                    "It matches the brand.",
                )
                .map_err(|e| e.to_string())?;
            }
            Ok(format!("did: {input}"))
        }
    }

    fn setup(limits: Limits) -> (Arc<ThreadManager>, ProjectId, Arc<Mutex<bool>>) {
        let projects = Arc::new(ProjectService::new(
            Arc::new(InMemoryProjects::new()),
            Arc::new(InMemoryStore::new()),
        ));
        let project = projects.create(&p("o"), "Clanky").unwrap().id;
        let m = ThreadManager::new(projects, limits);
        let hold = Arc::new(Mutex::new(false));
        m.set_runner(
            "clanky",
            Arc::new(Echo {
                hold: hold.clone(),
                ask: Some(m.clone()),
            }),
        );
        (m, project, hold)
    }

    fn wait(m: &ThreadManager, id: ThreadId, state: ThreadState) -> Thread {
        let start = Instant::now();
        loop {
            let t = m.get(id).unwrap();
            if t.state == state {
                return t;
            }
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "stuck in {:?}",
                t.state
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_thread_runs_reports_and_reopens() {
        let (m, project, _) = setup(Limits::default());
        let updates = Arc::new(Mutex::new(Vec::new()));
        let seen = updates.clone();
        m.on_update(move |u| seen.lock().unwrap().push(u.text.clone()));

        let t = m
            .spawn(
                &p("o"),
                project,
                "Fix login",
                "fix the login",
                Runner::Clanky,
            )
            .unwrap();
        let t = wait(&m, t.id, ThreadState::Done);
        assert_eq!(t.result.as_deref(), Some("did: fix the login"));
        assert_eq!(
            updates.lock().unwrap().as_slice(),
            ["\"Fix login\" is done: did: fix the login"]
        );
        assert_eq!(m.take_updates(project).len(), 1);
        assert!(m.take_updates(project).is_empty());

        m.message(&p("o"), t.id, "also the logout", false).unwrap();
        wait(&m, t.id, ThreadState::Done);
        let (_, messages) = m.read(&p("o"), t.id).unwrap();
        assert_eq!(messages.len(), 4);
        assert_eq!(messages[2].author, Author::Orchestrator);

        let t = m
            .spawn(&p("o"), project, "Break", "fail please", Runner::Clanky)
            .unwrap();
        wait(&m, t.id, ThreadState::Failed);
    }

    #[test]
    fn limits_queue_extra_threads() {
        let (m, project, hold) = setup(Limits {
            per_project: 2,
            total: 4,
        });
        *hold.lock().unwrap() = true;
        let ids: Vec<ThreadId> = (0..3)
            .map(|i| {
                m.spawn(&p("o"), project, &format!("T{i}"), "work", Runner::Clanky)
                    .unwrap()
                    .id
            })
            .collect();
        assert_eq!(m.load(project), (2, 1, 2));
        m.stop(&p("o"), ids[0]).unwrap();
        wait(&m, ids[2], ThreadState::Working);
        *hold.lock().unwrap() = false;
        wait(&m, ids[1], ThreadState::Done);
        wait(&m, ids[2], ThreadState::Done);
        assert_eq!(m.get(ids[0]).unwrap().state, ThreadState::Stopped);
    }

    #[test]
    fn only_the_person_answers_decisions() {
        let (m, project, _) = setup(Limits::default());
        let t = m
            .spawn(
                &p("o"),
                project,
                "Theme",
                "ask about colour",
                Runner::Clanky,
            )
            .unwrap();
        wait(&m, t.id, ThreadState::Blocked);
        let d = m.open_decisions(&p("o"), project).pop().unwrap();
        assert_eq!(d.options.len(), 2);
        assert_eq!(
            m.answer(&p("someone"), d.id, 0),
            Err(ThreadError::NotAllowed)
        );
        m.answer(&p("o"), d.id, 1).unwrap();
        let t = wait(&m, t.id, ThreadState::Done);
        assert_eq!(t.result.as_deref(), Some("did: The person chose: Grey."));
        assert!(m.open_decisions(&p("o"), project).is_empty());
    }

    #[test]
    fn strangers_see_nothing() {
        let (m, project, _) = setup(Limits::default());
        let t = m
            .spawn(&p("o"), project, "Secret", "work", Runner::Clanky)
            .unwrap();
        assert_eq!(m.read(&p("x"), t.id), Err(ThreadError::NotFound));
        assert!(m.list(&p("x"), project).is_empty());
        assert!(m
            .spawn(&p("x"), project, "Mine", "work", Runner::Clanky)
            .is_err());
        assert!(m
            .spawn(
                &p("o"),
                project,
                "Code",
                "work",
                Runner::Coding {
                    backend: "codex".into()
                }
            )
            .is_err());
    }

    #[test]
    fn threads_survive_a_restart() {
        let db = Arc::new(crate::sqlite::SqliteStore::in_memory().unwrap());
        let projects = Arc::new(ProjectService::new(db.clone(), db.clone()));
        let project = projects.create(&p("o"), "Clanky").unwrap().id;
        let hold = Arc::new(Mutex::new(false));
        let m = ThreadManager::with_store(projects.clone(), Limits::default(), db.clone());
        m.set_runner(
            "clanky",
            Arc::new(Echo {
                hold: hold.clone(),
                ask: Some(m.clone()),
            }),
        );
        let done = m
            .spawn(&p("o"), project, "Notes", "write notes", Runner::Clanky)
            .unwrap();
        wait(&m, done.id, ThreadState::Done);
        let asks = m
            .spawn(&p("o"), project, "Colour", "ask me", Runner::Clanky)
            .unwrap();
        wait(&m, asks.id, ThreadState::Blocked);
        *hold.lock().unwrap() = true;
        let busy = m
            .spawn(&p("o"), project, "Busy", "keep going", Runner::Clanky)
            .unwrap();
        wait(&m, busy.id, ThreadState::Working);

        // Clanky restarts: a new manager on the same database.
        let again = ThreadManager::with_store(projects, Limits::default(), db);
        let list = again.list(&p("o"), project);
        assert_eq!(list.len(), 3);
        let state = |id| list.iter().find(|t| t.id == id).unwrap().state;
        assert_eq!(state(done.id), ThreadState::Done);
        assert_eq!(state(asks.id), ThreadState::Blocked);
        assert_eq!(state(busy.id), ThreadState::Stopped);
        let (_, messages) = again.read(&p("o"), done.id).unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(again.open_decisions(&p("o"), project).len(), 1);
        *hold.lock().unwrap() = false;
    }

    #[test]
    fn deleting_a_project_removes_its_threads_for_good() {
        let db = Arc::new(crate::sqlite::SqliteStore::in_memory().unwrap());
        let projects = Arc::new(ProjectService::new(db.clone(), db.clone()));
        let gone = projects.create(&p("o"), "Old").unwrap().id;
        let kept = projects.create(&p("o"), "Kept").unwrap().id;
        let m = ThreadManager::with_store(projects.clone(), Limits::default(), db.clone());
        m.set_runner(
            "clanky",
            Arc::new(Echo {
                hold: Arc::new(Mutex::new(false)),
                ask: Some(m.clone()),
            }),
        );
        let a = m
            .spawn(&p("o"), gone, "Colour", "ask me", Runner::Clanky)
            .unwrap();
        wait(&m, a.id, ThreadState::Blocked);
        let b = m
            .spawn(&p("o"), kept, "Notes", "write notes", Runner::Clanky)
            .unwrap();
        wait(&m, b.id, ThreadState::Done);

        projects.delete(&p("o"), gone).unwrap();
        m.remove_project(gone);
        assert!(m.list(&p("o"), gone).is_empty());
        assert!(m.open_decisions(&p("o"), gone).is_empty());

        // Nothing of it stays in the database.
        let (threads, messages, decisions) = db.load_threads();
        assert!(threads.iter().all(|t| t.project == kept));
        assert!(messages.iter().all(|m| m.thread == b.id));
        assert!(decisions.is_empty());
        assert!(db.chat_lines(gone).is_empty());
        let again = ThreadManager::with_store(projects, Limits::default(), db);
        assert_eq!(again.list(&p("o"), kept).len(), 1);
    }
    fn tool(m: &Arc<ThreadManager>, name: &str) -> ThreadTool {
        tools(m.clone())
            .into_iter()
            .find(|t| t.spec.name == name)
            .unwrap()
    }

    #[test]
    fn a_thread_keeps_a_checklist_and_can_be_renamed() {
        let db = Arc::new(crate::sqlite::SqliteStore::in_memory().unwrap());
        let projects = Arc::new(ProjectService::new(db.clone(), db.clone()));
        let project = projects.create(&p("o"), "Clanky").unwrap();
        let m = ThreadManager::with_store(projects.clone(), Limits::default(), db.clone());
        m.set_runner(
            "clanky",
            Arc::new(Echo {
                hold: Arc::new(Mutex::new(false)),
                ask: None,
            }),
        );
        let t = m
            .spawn(&p("o"), project.id, "Fix login", "fix it", Runner::Clanky)
            .unwrap();
        wait(&m, t.id, ThreadState::Done);
        let owner = p("o");
        let inside = ToolContext {
            principal: &owner,
            conversation_id: "thread",
            project: Some(&project),
            thread: Some(t.id),
        };
        let out = tool(&m, "thread_progress")
            .call(
                &inside,
                json!({"steps": [
                    {"text": "Read the code", "state": "done"},
                    {"text": "Fix it", "state": "now"},
                    {"text": "  ", "state": "todo"},
                    {"text": "Open a pull request", "state": "todo"}
                ]}),
            )
            .unwrap();
        assert_eq!(out, "Checklist shown: 1 of 3 done.");
        let steps = m.get(t.id).unwrap().steps;
        assert_eq!(steps[1].state, StepState::Now);

        // A thread renames itself, never another one.
        tool(&m, "thread_rename")
            .call(&inside, json!({"title": "Fix the login form"}))
            .unwrap();
        assert!(tool(&m, "thread_rename")
            .call(&inside, json!({"id": 7, "title": "Other"}))
            .is_err());
        // The person renames from the thread page.
        m.rename(&owner, t.id, "  Fix sign-in  ").unwrap();
        assert!(m.rename(&p("stranger"), t.id, "Mine").is_err());
        assert!(m.rename(&owner, t.id, " ").is_err());

        // Both survive a restart.
        let again = ThreadManager::with_store(projects, Limits::default(), db);
        let t = again.get(t.id).unwrap();
        assert_eq!(t.title, "Fix sign-in");
        assert_eq!(t.steps.len(), 3);
        let (_, messages) = again.read(&owner, t.id).unwrap();
        assert!(messages.iter().all(|m| m.at > 0));
    }

    #[test]
    fn the_orchestrator_cites_only_what_the_person_wrote() {
        let (m, project, hold) = setup(Limits::default());
        *hold.lock().unwrap() = true;
        let t = m
            .spawn(&p("o"), project, "Notes", "write notes", Runner::Clanky)
            .unwrap();
        // Nothing to cite outside a turn.
        assert!(m.forward(&p("o"), t.id, "see above").is_err());
        m.set_citable(project, Some((&p("o"), " Also add dates. ")));
        m.forward(&p("o"), t.id, "From the project chat.").unwrap();
        let (_, messages) = m.read(&p("o"), t.id).unwrap();
        let last: Vec<_> = messages.iter().rev().take(2).collect();
        assert_eq!(last[1].author, Author::Person(UserId::new("o")));
        assert_eq!(last[1].text, "Also add dates.");
        assert_eq!(last[0].author, Author::Orchestrator);
        m.set_citable(project, None);
        assert!(m.forward(&p("o"), t.id, "").is_err());
        *hold.lock().unwrap() = false;
    }

    /// Waits mid-step for a yes, like a tool call that asks first.
    struct AsksFirst(Weak<ThreadManager>);

    impl ThreadRunner for AsksFirst {
        fn run(&self, thread: &Thread, _: &str) -> Result<String, String> {
            let m = self.0.upgrade().unwrap();
            let option = |label: &str| DecisionOption {
                label: label.into(),
                consequence: String::new(),
            };
            let answer = m.ask_and_wait(
                Some(thread.id),
                thread.project,
                &thread.started_by.user,
                "Run a command?",
                "ls -la",
                vec![option("Allow"), option("Don't allow")],
                0,
                Duration::from_secs(5),
            );
            Ok(format!("answer: {answer:?}"))
        }
    }

    #[test]
    fn a_thread_waits_on_a_card_for_a_yes() {
        let (m, project, _) = setup(Limits::default());
        m.set_runner("clanky", Arc::new(AsksFirst(Arc::downgrade(&m))));
        let owner = p("o");
        let t = m
            .spawn(&owner, project, "List files", "look around", Runner::Clanky)
            .unwrap();
        wait(&m, t.id, ThreadState::Blocked);
        let d = m.open_decisions(&owner, project).pop().unwrap();
        assert!(d.waiting);
        assert_eq!((d.thread, d.detail.as_str()), (Some(t.id), "ls -la"));
        assert!(m
            .take_updates(project)
            .iter()
            .any(|u| u.state == ThreadState::Blocked));
        // The answer goes to the waiting step, not to the thread as a new message.
        assert_eq!(m.answer(&owner, d.id, 0), Ok(Answered::Resumed));
        let done = wait(&m, t.id, ThreadState::Done);
        assert_eq!(done.result.as_deref(), Some("answer: Some(0)"));

        // Stopping the thread withdraws the card.
        let t = m
            .spawn(&owner, project, "List more", "look around", Runner::Clanky)
            .unwrap();
        wait(&m, t.id, ThreadState::Blocked);
        m.stop(&owner, t.id).unwrap();
        let start = Instant::now();
        while !m.open_decisions(&owner, project).is_empty() {
            assert!(start.elapsed() < Duration::from_secs(5), "card stayed");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(m.get(t.id).unwrap().state, ThreadState::Stopped);
    }

    #[test]
    fn clanky_asks_in_the_project_chat() {
        let db = Arc::new(crate::sqlite::SqliteStore::in_memory().unwrap());
        let projects = Arc::new(ProjectService::new(db.clone(), db.clone()));
        let project = projects.create(&p("o"), "Clanky").unwrap();
        let m = ThreadManager::with_store(projects.clone(), Limits::default(), db.clone());
        let owner = p("o");
        let chat = ToolContext {
            principal: &owner,
            conversation_id: "project",
            project: Some(&project),
            thread: None,
        };
        tool(&m, "project_ask")
            .call(
                &chat,
                json!({
                    "question": "Watch pull requests?",
                    "options": [
                        {"label": "Yes", "consequence": "A thread watches them."},
                        {"label": "No", "consequence": "Nothing changes."}
                    ],
                    "recommended": 0
                }),
            )
            .unwrap();
        let d = m.open_decisions(&owner, project.id).pop().unwrap();
        assert_eq!(d.thread, None);
        // It survives a restart, and only the person it is for answers it.
        let m = ThreadManager::with_store(projects.clone(), Limits::default(), db.clone());
        assert_eq!(m.open_decisions(&owner, project.id).len(), 1);
        assert_eq!(
            m.answer(&p("someone"), d.id, 0),
            Err(ThreadError::NotAllowed)
        );
        assert_eq!(
            m.answer(&owner, d.id, 1).unwrap(),
            Answered::Project {
                project: project.id,
                text: "Watch pull requests? I chose: No.".into()
            }
        );
        assert!(m.open_decisions(&owner, project.id).is_empty());
        // Threads can't use it, and it goes with the project.
        let inside = ToolContext {
            thread: Some(ThreadId(9)),
            ..chat
        };
        assert!(tool(&m, "project_ask")
            .call(
                &inside,
                json!({"question": "?", "options": [], "recommended": 0})
            )
            .is_err());
        projects.delete(&owner, project.id).unwrap();
        m.remove_project(project.id);
        assert!(db.load_threads().2.is_empty());
    }
}
