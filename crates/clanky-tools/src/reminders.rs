//! The clock, notifications and reminders. Reminders are kept in `tools.json` on this
//! device and fire as a notification plus a word from Clanky, also when they came due
//! while Clanky was closed.

use crate::common::{text, FnTool};
use crate::State;
use chrono::{DateTime, Local, NaiveDateTime, TimeZone};
use clanky_agent::{Effect, ToolError};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reminder {
    pub id: u64,
    pub text: String,
    /// Unix seconds.
    pub due: i64,
    /// Who asked for it.
    pub user: String,
}

const KEY: &str = "reminders";

pub fn load(state: &State) -> Vec<Reminder> {
    state.settings.get(KEY, Vec::new())
}

fn save(state: &State, list: &[Reminder]) -> Result<(), ToolError> {
    state
        .settings
        .set(KEY, list)
        .map_err(|e| ToolError(format!("could not save reminders: {e}")))
}

fn local(ts: i64) -> String {
    Local
        .timestamp_opt(ts, 0)
        .single()
        .map(|t| t.format("%a %-d %b %Y %H:%M").to_string())
        .unwrap_or_else(|| ts.to_string())
}

/// Reads `at` as RFC 3339, or as a local date and time without an offset.
pub fn parse_at(at: &str) -> Result<i64, ToolError> {
    let at = at.trim();
    if let Ok(t) = DateTime::parse_from_rfc3339(at) {
        return Ok(t.timestamp());
    }
    for f in [
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d %H:%M",
    ] {
        if let Ok(n) = NaiveDateTime::parse_from_str(at, f) {
            return Local
                .from_local_datetime(&n)
                .earliest()
                .map(|t| t.timestamp())
                .ok_or_else(|| ToolError(format!("{at} does not exist in this time zone")));
        }
    }
    Err(format!("cannot read \"{at}\"; use 2026-12-01T09:30 or in_minutes").into())
}

/// Wakes the reminder thread when the list changes and stops it on teardown.
#[derive(Default)]
pub struct Scheduler {
    stopped: Mutex<bool>,
    changed: Condvar,
}

impl Scheduler {
    pub fn poke(&self) {
        self.changed.notify_all();
    }

    pub fn stop(&self) {
        *self.stopped.lock().unwrap() = true;
        self.changed.notify_all();
    }

    /// Fires due reminders until stopped. Runs on its own thread.
    pub fn run(&self, state: &State) {
        let mut stopped = self.stopped.lock().unwrap();
        while !*stopped {
            let now = Local::now().timestamp();
            let list = load(state);
            let (due, rest): (Vec<_>, Vec<_>) = list.into_iter().partition(|r| r.due <= now);
            if !due.is_empty() {
                let _ = save(state, &rest);
                drop(stopped);
                for r in due {
                    let late = now - r.due > 120;
                    state.announce(&if late {
                        format!("Reminder (from {}): {}", local(r.due), r.text)
                    } else {
                        format!("Reminder: {}", r.text)
                    });
                }
                stopped = self.stopped.lock().unwrap();
                continue;
            }
            let wait = rest
                .iter()
                .map(|r| r.due - now)
                .min()
                .unwrap_or(3600)
                .clamp(1, 60) as u64;
            stopped = self
                .changed
                .wait_timeout(stopped, Duration::from_secs(wait))
                .unwrap()
                .0;
        }
    }
}

fn set(
    state: &State,
    scheduler: &Scheduler,
    user: &str,
    input: Value,
) -> Result<String, ToolError> {
    let what = text(&input, "text")?.trim().to_string();
    let now = Local::now().timestamp();
    let due = match (
        input.get("in_minutes").and_then(Value::as_f64),
        input.get("at").and_then(Value::as_str),
    ) {
        (Some(m), _) if m > 0.0 => now + (m * 60.0).round() as i64,
        (_, Some(at)) => parse_at(at)?,
        _ => return Err("give \"at\" or \"in_minutes\"".into()),
    };
    if due <= now {
        return Err(format!("{} is in the past", local(due)).into());
    }
    let mut list = load(state);
    let id = list.iter().map(|r| r.id).max().unwrap_or(0) + 1;
    list.push(Reminder {
        id,
        text: what,
        due,
        user: user.to_string(),
    });
    save(state, &list)?;
    scheduler.poke();
    Ok(format!("Reminder {id} set for {}.", local(due)))
}

fn list_for(state: &State, user: &str) -> String {
    let mut mine: Vec<Reminder> = load(state).into_iter().filter(|r| r.user == user).collect();
    mine.sort_by_key(|r| r.due);
    if mine.is_empty() {
        return "No reminders.".into();
    }
    mine.iter()
        .map(|r| format!("{}. {}: {}", r.id, local(r.due), r.text))
        .collect::<Vec<_>>()
        .join("\n")
}

fn cancel(
    state: &State,
    scheduler: &Scheduler,
    user: &str,
    input: Value,
) -> Result<String, ToolError> {
    let id = input
        .get("id")
        .and_then(Value::as_u64)
        .ok_or("\"id\" is required")?;
    let mut list = load(state);
    let before = list.len();
    list.retain(|r| !(r.id == id && r.user == user));
    if list.len() == before {
        return Err(format!("no reminder {id}").into());
    }
    save(state, &list)?;
    scheduler.poke();
    Ok(format!("Reminder {id} cancelled."))
}

/// `clock_now` is always on: the model needs it to plan anything with a date.
pub fn clock_tool() -> FnTool {
    FnTool::new(
        "clock_now",
        "The current local date, time and time zone offset.",
        json!({"type": "object", "properties": {}}),
        Effect::Read,
        |_, _| {
            let now = Local::now();
            Ok(format!(
                "{} ({})",
                now.format("%A %-d %B %Y, %H:%M"),
                now.to_rfc3339_opts(chrono::SecondsFormat::Secs, false)
            ))
        },
    )
}

pub fn tools(state: Arc<State>, scheduler: Arc<Scheduler>) -> Vec<FnTool> {
    let (s1, s2, s3, s4) = (state.clone(), state.clone(), state.clone(), state);
    let (k1, k2) = (scheduler.clone(), scheduler);
    vec![
        FnTool::new(
            "notify",
            "Show a notification on this computer right now.",
            json!({
                "type": "object",
                "properties": {
                    "title": {"type": "string"},
                    "body": {"type": "string"}
                },
                "required": ["body"]
            }),
            Effect::Write,
            move |_, input| {
                let body = text(&input, "body")?;
                let title = input
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("Clanky");
                s1.notify(title, body)?;
                Ok("Shown.".into())
            },
        ),
        FnTool::new(
            "reminder_set",
            "Remind the person later with a notification. Give in_minutes, or at as a local \
             time like 2026-12-01T09:30 (check clock_now first).",
            json!({
                "type": "object",
                "properties": {
                    "text": {"type": "string", "description": "What to remind them of"},
                    "at": {"type": "string"},
                    "in_minutes": {"type": "number"}
                },
                "required": ["text"]
            }),
            Effect::Write,
            move |ctx, input| set(&s2, &k1, ctx.principal.user.as_str(), input),
        ),
        FnTool::new(
            "reminder_list",
            "List the person's upcoming reminders.",
            json!({"type": "object", "properties": {}}),
            Effect::Read,
            move |ctx, _| Ok(list_for(&s3, ctx.principal.user.as_str())),
        ),
        FnTool::new(
            "reminder_cancel",
            "Cancel a reminder by its number.",
            json!({
                "type": "object",
                "properties": {"id": {"type": "integer"}},
                "required": ["id"]
            }),
            Effect::Write,
            move |ctx, input| cancel(&s4, &k2, ctx.principal.user.as_str(), input),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_times() {
        assert_eq!(parse_at("2026-12-01T09:30:00Z").unwrap(), 1_796_117_400);
        assert_eq!(
            parse_at("2026-12-01T10:30:00+01:00").unwrap(),
            1_796_117_400
        );
        let local = parse_at("2026-12-01T09:30").unwrap();
        assert_eq!(parse_at("2026-12-01 09:30").unwrap(), local);
        assert!(parse_at("tomorrow").is_err());
    }

    #[test]
    fn sets_lists_cancels_and_fires() {
        let state = Arc::new(State::for_tests(vec![]));
        let scheduler = Arc::new(Scheduler::default());
        assert!(set(
            &state,
            &scheduler,
            "owner",
            json!({"text": "tea", "in_minutes": 0})
        )
        .is_err());
        let out = set(
            &state,
            &scheduler,
            "owner",
            json!({"text": "tea", "in_minutes": 5}),
        )
        .unwrap();
        assert!(out.starts_with("Reminder 1 set for"), "{out}");
        set(
            &state,
            &scheduler,
            "kid",
            json!({"text": "teeth", "in_minutes": 1}),
        )
        .unwrap();
        assert!(list_for(&state, "owner").contains(": tea"));
        assert!(!list_for(&state, "owner").contains("teeth"));
        assert!(cancel(&state, &scheduler, "owner", json!({"id": 2})).is_err());
        cancel(&state, &scheduler, "owner", json!({"id": 1})).unwrap();
        assert_eq!(list_for(&state, "owner"), "No reminders.");

        // A reminder that is already due fires on the scheduler thread.
        let mut list = load(&state);
        list[0].due = Local::now().timestamp() - 1;
        save(&state, &list).unwrap();
        let (st, sc) = (state.clone(), scheduler.clone());
        let worker = std::thread::spawn(move || sc.run(&st));
        for _ in 0..100 {
            if !state.announced().is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        scheduler.stop();
        worker.join().unwrap();
        assert_eq!(state.announced(), ["Reminder: teeth"]);
        assert!(load(&state).is_empty());
    }
}
