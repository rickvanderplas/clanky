//! Runs project threads on a coding agent (ADR 0003, section 7): a thread with
//! `Runner::Coding` gets a coding task in its own worktree. The agent's plan becomes the
//! thread's checklist, its permission requests become decision cards, and its summary
//! the thread's reply.

use crate::event::{PermissionAnswer, PermissionRequest, StepStatus, TaskEvent, TaskState};
use crate::service::{CodeService, StartTask, TaskId};
use clanky_agent::thread::{DecisionOption, Runner, Step, StepState, Thread, ThreadRunner};
use clanky_agent::{ProjectService, ThreadId, ThreadManager, ThreadState};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

/// How often a thread looks at its coding task while it waits.
const POLL: Duration = Duration::from_millis(250);

/// The options of a permission card, with the answer each one gives.
const PERMISSION_OPTIONS: [(&str, &str, PermissionAnswer); 3] = [
    (
        "Allow once",
        "The agent does this one thing and asks again next time.",
        PermissionAnswer::AllowOnce,
    ),
    (
        "Always allow in this project",
        "The agent may do this kind of thing here from now on without asking.",
        PermissionAnswer::AlwaysInProject,
    ),
    (
        "Deny",
        "The agent may not; it looks for another way or stops.",
        PermissionAnswer::Deny,
    ),
];

/// The `"coding"` thread runner.
pub struct CodingRunner {
    code: CodeService,
    projects: Arc<ProjectService>,
    threads: Weak<ThreadManager>,
    /// The coding task of each thread.
    tasks: Mutex<HashMap<ThreadId, TaskId>>,
    /// A permission request shown to the person as a decision card, per thread.
    asking: Mutex<HashMap<ThreadId, PermissionRequest>>,
}

impl CodingRunner {
    pub fn new(
        code: CodeService,
        projects: Arc<ProjectService>,
        threads: &Arc<ThreadManager>,
    ) -> Self {
        Self {
            code,
            projects,
            threads: Arc::downgrade(threads),
            tasks: Mutex::default(),
            asking: Mutex::default(),
        }
    }

    fn start(&self, thread: &Thread, goal: &str) -> Result<TaskId, String> {
        let project = self
            .projects
            .get(&thread.started_by, thread.project)
            .map_err(|e| e.to_string())?;
        let backend = match &thread.runner {
            Runner::Coding { backend } if !backend.is_empty() => Some(backend.clone()),
            _ => None,
        };
        let id = self.code.start(StartTask {
            principal: thread.started_by.clone(),
            project,
            goal: goal.to_string(),
            backend,
            test_command: None,
            resume: None,
            thread: Some(thread.id),
        })?;
        self.tasks.lock().unwrap().insert(thread.id, id);
        Ok(id)
    }

    /// Waits until the task needs the person or stops, keeping the checklist current.
    fn wait(&self, thread: &Thread, task: TaskId) -> Result<String, String> {
        let who = &thread.started_by;
        let mut shown: Option<Vec<Step>> = None;
        loop {
            let threads = self.threads.upgrade().ok_or("Clanky is shutting down")?;
            if threads.get(thread.id).map(|t| t.state) == Some(ThreadState::Stopped) {
                let _ = self.code.cancel(who, task);
                return Err("the thread was stopped".into());
            }
            let info = self.code.info(who, task)?;
            let events = self.code.events(who, task)?;
            if let Some(steps) = plan_steps(&events) {
                if shown.as_ref() != Some(&steps) {
                    let _ = threads.set_steps(thread.id, steps.clone());
                    shown = Some(steps);
                }
            }
            match info.state {
                TaskState::Starting | TaskState::Running => {}
                TaskState::NeedsYou => {
                    let Some(req) = info.waiting.first().cloned() else {
                        std::thread::sleep(POLL);
                        continue;
                    };
                    threads
                        .ask(
                            thread.id,
                            &format!("May the coding agent do this? {}", req.title),
                            PERMISSION_OPTIONS
                                .iter()
                                .map(|(label, consequence, _)| DecisionOption {
                                    label: (*label).into(),
                                    consequence: (*consequence).into(),
                                })
                                .collect(),
                            0,
                            "It runs in the thread's own worktree, apart from your checkout.",
                        )
                        .map_err(|e| e.to_string())?;
                    let text = format!("The coding agent waits for your permission: {}", req.title);
                    self.asking.lock().unwrap().insert(thread.id, req);
                    return Ok(text);
                }
                TaskState::Review | TaskState::Accepted => {
                    return Ok(result_text(&events, info.branch.as_deref()));
                }
                TaskState::Rejected => return Ok("The changes were rejected.".into()),
                TaskState::Cancelled => return Err("the coding run was cancelled".into()),
                TaskState::Failed => {
                    return Err(events
                        .iter()
                        .rev()
                        .find_map(|e| match e {
                            TaskEvent::Failed { error } => Some(error.clone()),
                            _ => None,
                        })
                        .unwrap_or_else(|| "the coding run failed".into()))
                }
            }
            std::thread::sleep(POLL);
        }
    }
}

impl ThreadRunner for CodingRunner {
    fn run(&self, thread: &Thread, input: &str) -> Result<String, String> {
        let who = &thread.started_by;
        let task = self.tasks.lock().unwrap().get(&thread.id).copied();
        let asking = self.asking.lock().unwrap().remove(&thread.id);
        let task = match (task, asking) {
            // The person answered the permission card.
            (Some(task), Some(req)) => {
                let answer = chosen(input).unwrap_or(PermissionAnswer::Deny);
                self.code.answer(who, task, &req.id, answer)?;
                task
            }
            (Some(task), None) => match self.code.send(who, task, input) {
                Ok(()) => task,
                // The run ended (accepted, rejected, cancelled): start over.
                Err(_) => self.start(thread, input)?,
            },
            (None, _) => self.start(thread, input)?,
        };
        self.wait(thread, task)
    }
}

/// The permission answer in the person's choice, as `ThreadManager::answer` words it.
fn chosen(input: &str) -> Option<PermissionAnswer> {
    let choice = input
        .lines()
        .find_map(|l| l.trim().strip_prefix("The person chose: "))?;
    PERMISSION_OPTIONS
        .iter()
        .find(|(label, _, _)| choice.trim_end_matches('.') == *label)
        .map(|(_, _, answer)| *answer)
}

/// The agent's latest plan as a thread checklist.
fn plan_steps(events: &[TaskEvent]) -> Option<Vec<Step>> {
    events.iter().rev().find_map(|e| match e {
        TaskEvent::Plan { steps } => Some(
            steps
                .iter()
                .map(|s| Step {
                    text: s.text.clone(),
                    state: match s.status {
                        StepStatus::Pending => StepState::Todo,
                        StepStatus::InProgress => StepState::Now,
                        StepStatus::Done => StepState::Done,
                    },
                })
                .collect(),
        ),
        _ => None,
    })
}

/// The thread's reply when the agent finished: the checked summary and the branch.
fn result_text(events: &[TaskEvent], branch: Option<&str>) -> String {
    let summary = events.iter().rev().find_map(|e| match e {
        TaskEvent::Finished { summary } => Some(summary),
        _ => None,
    });
    let mut out = match summary {
        Some(s) => {
            let mut out = s.what_changed.clone();
            for w in &s.warnings {
                out.push_str(&format!("\n\n**Check:** {w}"));
            }
            if !s.risk_line.is_empty() {
                out.push_str(&format!("\n\n{}", s.risk_line));
            }
            for n in &s.not_done {
                out.push_str(&format!("\n- Not done: {n}"));
            }
            out
        }
        None => "The coding agent finished.".to_string(),
    };
    if let Some(b) = branch {
        out.push_str(&format!(
            "\n\nThe changes wait for your review on `{b}`, in the Code tab."
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_persons_choice() {
        assert_eq!(
            chosen("The person chose: Always allow in this project."),
            Some(PermissionAnswer::AlwaysInProject)
        );
        assert_eq!(
            chosen("Something else\nThe person chose: Allow once."),
            Some(PermissionAnswer::AllowOnce)
        );
        assert_eq!(chosen("go ahead"), None);
    }
}
