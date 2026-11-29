//! What Clanky is doing right now. Statuses and priorities follow docs/overlay/STATUSES.md.

use crate::{Context, EventBus, Module, ModuleError};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    NeedsYou,
    Error,
    Done,
    Subagents,
    Running,
    Writing,
    Reading,
    Thinking,
    Compacting,
    /// Says hello: at startup and when waking up. Transient.
    Greeting,
    Idle,
    /// Nothing happened for a while.
    Sleeping,
}

impl Status {
    /// All statuses by priority, highest first.
    pub const ALL: [Status; 12] = [
        Status::NeedsYou,
        Status::Error,
        Status::Done,
        Status::Subagents,
        Status::Running,
        Status::Writing,
        Status::Reading,
        Status::Thinking,
        Status::Compacting,
        Status::Greeting,
        Status::Idle,
        Status::Sleeping,
    ];

    /// Stable id, also used as the sprite animation name.
    pub fn id(self) -> &'static str {
        match self {
            Status::NeedsYou => "needs_you",
            Status::Error => "error",
            Status::Done => "done",
            Status::Subagents => "subagents",
            Status::Running => "running",
            Status::Writing => "writing",
            Status::Reading => "reading",
            Status::Thinking => "thinking",
            Status::Compacting => "compacting",
            Status::Greeting => "greeting",
            Status::Idle => "idle",
            Status::Sleeping => "sleeping",
        }
    }

    /// User-facing label.
    pub fn label(self) -> &'static str {
        match self {
            Status::NeedsYou => "Needs you",
            Status::Error => "Oops",
            Status::Done => "Done",
            Status::Subagents => "Helpers busy",
            Status::Running => "Running command",
            Status::Writing => "Writing",
            Status::Reading => "Reading",
            Status::Thinking => "Thinking",
            Status::Compacting => "Tidying up",
            Status::Greeting => "Hello",
            Status::Idle => "",
            Status::Sleeping => "Sleeping",
        }
    }

    /// Lower number = higher priority.
    pub fn priority(self) -> usize {
        Self::ALL.iter().position(|s| *s == self).unwrap()
    }

    /// Transient statuses revert to the previous status after a short delay.
    pub fn is_transient(self) -> bool {
        matches!(self, Status::Done | Status::Error | Status::Greeting)
    }
}

/// Published whenever the visible status changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatusChanged {
    pub status: Status,
    pub previous: Status,
}

struct State {
    current: Status,
    base: Status,
    generation: u64,
}

/// Service provided by [`StatusModule`].
pub struct StatusService {
    events: EventBus,
    transient: Duration,
    state: Arc<Mutex<State>>,
}

impl StatusService {
    pub fn new(events: EventBus, transient: Duration) -> Self {
        Self {
            events,
            transient,
            state: Arc::new(Mutex::new(State {
                current: Status::Idle,
                base: Status::Idle,
                generation: 0,
            })),
        }
    }

    pub fn current(&self) -> Status {
        self.state.lock().unwrap().current
    }

    pub fn set(&self, status: Status) {
        let (previous, generation) = {
            let mut st = self.state.lock().unwrap();
            st.generation += 1;
            if !status.is_transient() {
                st.base = status;
            }
            let previous = std::mem::replace(&mut st.current, status);
            (previous, st.generation)
        };
        if previous != status {
            self.events.publish(StatusChanged { status, previous });
        }
        if status.is_transient() {
            let state = self.state.clone();
            let events = self.events.clone();
            let delay = self.transient;
            std::thread::spawn(move || {
                std::thread::sleep(delay);
                let change = {
                    let mut st = state.lock().unwrap();
                    // Only revert if nothing else changed the status in the meantime.
                    (st.generation == generation && st.current != st.base).then(|| {
                        let base = st.base;
                        let previous = std::mem::replace(&mut st.current, base);
                        StatusChanged {
                            status: st.current,
                            previous,
                        }
                    })
                };
                if let Some(c) = change {
                    events.publish(c);
                }
            });
        }
    }
}

pub struct StatusModule;

impl Module for StatusModule {
    fn id(&self) -> &'static str {
        "status"
    }
    fn name(&self) -> &'static str {
        "Status"
    }
    fn setup(&mut self, ctx: &Context) -> Result<(), ModuleError> {
        let ms = ctx.settings.get("transient_ms", 3000u64);
        ctx.provide(Arc::new(StatusService::new(
            ctx.events.clone(),
            Duration::from_millis(ms),
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_roundtrip_through_serde() {
        for s in Status::ALL {
            assert_eq!(serde_json::to_value(s).unwrap(), s.id());
        }
        assert_eq!(Status::NeedsYou.priority(), 0);
        assert_eq!(Status::Idle.priority(), 10);
    }

    #[test]
    fn transient_status_reverts_and_emits_events() {
        let bus = EventBus::new();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        bus.subscribe::<StatusChanged>(move |e| s.lock().unwrap().push(e.status));
        let svc = StatusService::new(bus, Duration::from_millis(20));
        svc.set(Status::Thinking);
        svc.set(Status::Done);
        assert_eq!(svc.current(), Status::Done);
        // The revert updates the state before it publishes, so wait for the event itself.
        let start = std::time::Instant::now();
        while seen.lock().unwrap().len() < 3 {
            assert!(start.elapsed() < Duration::from_secs(5), "never reverted");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(svc.current(), Status::Thinking);
        assert_eq!(
            *seen.lock().unwrap(),
            [Status::Thinking, Status::Done, Status::Thinking]
        );
    }

    #[test]
    fn newer_status_cancels_pending_revert() {
        let svc = StatusService::new(EventBus::new(), Duration::from_millis(20));
        svc.set(Status::Done);
        svc.set(Status::NeedsYou);
        std::thread::sleep(Duration::from_millis(80));
        assert_eq!(svc.current(), Status::NeedsYou);
    }
}
