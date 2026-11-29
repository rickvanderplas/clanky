//! Clanky's day: he says hello when he starts, dozes off when nothing happens for a while,
//! and wakes up (with another hello) as soon as you interact with him or he gets to work.

use crate::preferences::{PreferencesChanged, PreferencesService};
use crate::status::{Status, StatusChanged, StatusService};
use crate::{Context, Module, ModuleError, Subscription};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How often the sleep timer is checked.
const TICK: Duration = Duration::from_millis(500);

struct State {
    last_activity: Instant,
    /// `None` means never fall asleep.
    sleep_after: Option<Duration>,
}

/// Service provided by [`PresenceModule`].
pub struct PresenceService {
    status: Arc<StatusService>,
    state: Mutex<State>,
}

impl PresenceService {
    pub fn new(status: Arc<StatusService>, sleep_after: Option<Duration>) -> Self {
        Self {
            status,
            state: Mutex::new(State {
                last_activity: Instant::now(),
                sleep_after,
            }),
        }
    }

    pub fn set_sleep_after(&self, sleep_after: Option<Duration>) {
        self.state.lock().unwrap().sleep_after = sleep_after;
    }

    /// Something happened (you clicked or typed, or Clanky got to work): reset the sleep
    /// timer, and wake him with a hello if he was asleep.
    pub fn activity(&self) {
        self.state.lock().unwrap().last_activity = Instant::now();
        if self.status.current() == Status::Sleeping {
            self.greet();
        }
    }

    /// Plays the greeting, then returns to idle.
    pub fn greet(&self) {
        self.status.set(Status::Idle);
        self.status.set(Status::Greeting);
    }

    /// Pretends the last activity was `ago` earlier, so tests don't have to wait.
    #[cfg(test)]
    fn backdate(&self, ago: Duration) {
        let mut st = self.state.lock().unwrap();
        st.last_activity = Instant::now().checked_sub(ago).unwrap_or(st.last_activity);
    }

    /// Falls asleep when Clanky has been idle for long enough. Returns true if he did.
    pub fn check(&self) -> bool {
        let due = {
            let st = self.state.lock().unwrap();
            st.sleep_after
                .is_some_and(|after| st.last_activity.elapsed() >= after)
        };
        if due && self.status.current() == Status::Idle {
            self.status.set(Status::Sleeping);
            return true;
        }
        false
    }
}

fn minutes(mins: u32) -> Option<Duration> {
    (mins > 0).then(|| Duration::from_secs(u64::from(mins) * 60))
}

#[derive(Default)]
pub struct PresenceModule {
    stop: Arc<AtomicBool>,
    subscriptions: Vec<Subscription>,
}

impl Module for PresenceModule {
    fn id(&self) -> &'static str {
        "presence"
    }
    fn name(&self) -> &'static str {
        "Presence"
    }
    fn depends_on(&self) -> &'static [&'static str] {
        &["status", "preferences"]
    }
    fn setup(&mut self, ctx: &Context) -> Result<(), ModuleError> {
        let status = ctx.require::<StatusService>()?;
        let prefs = ctx.require::<PreferencesService>()?;
        let svc = Arc::new(PresenceService::new(
            status,
            minutes(prefs.get().sleep_after_mins),
        ));

        // Work counts as activity; our own idle, sleep and greeting changes don't.
        let s = svc.clone();
        self.subscriptions
            .push(ctx.events.subscribe::<StatusChanged>(move |e| {
                if !matches!(e.status, Status::Idle | Status::Sleeping | Status::Greeting) {
                    s.activity();
                }
            }));
        let s = svc.clone();
        self.subscriptions
            .push(ctx.events.subscribe::<PreferencesChanged>(move |e| {
                s.set_sleep_after(minutes(e.current.sleep_after_mins));
            }));

        self.stop = Arc::new(AtomicBool::new(false));
        let stop = self.stop.clone();
        let s = svc.clone();
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                std::thread::sleep(TICK);
                s.check();
            }
        });

        // The greeting at startup is triggered by the UI once it can show it.
        ctx.provide(svc)
    }
    fn teardown(&mut self, ctx: &Context) {
        self.stop.store(true, Ordering::Relaxed);
        for sub in self.subscriptions.drain(..) {
            ctx.events.unsubscribe(sub);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::EventBus;

    #[test]
    fn sleeps_when_idle_and_wakes_with_a_greeting() {
        // Long delays and a backdated clock: nothing here depends on scheduler timing.
        let status = Arc::new(StatusService::new(
            EventBus::new(),
            Duration::from_millis(500),
        ));
        let svc = PresenceService::new(status.clone(), Some(Duration::from_secs(60)));

        assert!(!svc.check(), "not yet");
        svc.backdate(Duration::from_secs(61));
        status.set(Status::Thinking);
        assert!(!svc.check(), "only falls asleep when idle");
        status.set(Status::Idle);
        assert!(svc.check());
        assert_eq!(status.current(), Status::Sleeping);

        svc.activity();
        assert_eq!(status.current(), Status::Greeting);
        wait_until(|| status.current() == Status::Idle);
        assert!(!svc.check(), "activity reset the timer");
    }

    fn wait_until(mut f: impl FnMut() -> bool) {
        let start = std::time::Instant::now();
        while !f() {
            assert!(start.elapsed() < Duration::from_secs(5), "timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn never_sleeps_when_disabled() {
        let status = Arc::new(StatusService::new(EventBus::new(), Duration::from_secs(1)));
        let svc = PresenceService::new(status.clone(), None);
        svc.backdate(Duration::from_secs(24 * 60 * 60));
        assert!(!svc.check());
        assert_eq!(status.current(), Status::Idle);
    }
}
