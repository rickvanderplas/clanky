//! Usage tracking: tokens, cost and duration of every model call, and the plan limits that
//! Claude Code reports (5-hour window, weekly limit).
//!
//! Providers fill [`Usage`] from what their own responses say; nothing is fetched from
//! unofficial endpoints. The agent records one [`UsageRecord`] per call in a [`UsageStore`]
//! (SQLite in the app, memory in tests), and [`UsageService`] sums them for the UI.

use crate::identity::UserId;
use crate::project::ProjectId;
use crate::thread::ThreadId;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// What one model call used, as reported by the provider.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    /// The model that answered, when the provider says.
    pub model: Option<String>,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    /// Cost in US dollars. For Claude Code this is what the call would cost on the API; a
    /// subscription pays for it with plan usage instead.
    pub cost_usd: Option<f64>,
}

/// One usage window of a plan, e.g. the 5-hour window or the weekly limit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LimitWindow {
    /// `five_hour`, `seven_day`, ... as Claude Code names it.
    pub kind: String,
    /// 0.0 to 1.0.
    pub utilization: Option<f64>,
    /// Unix seconds.
    pub resets_at: Option<u64>,
    /// `allowed`, `allowed_warning` or `rejected`.
    pub status: String,
}

/// Plan limits as last reported by a provider.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlanLimits {
    pub provider: String,
    pub windows: Vec<LimitWindow>,
    /// Unix seconds when this was reported.
    pub updated: u64,
}

/// One model call.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageRecord {
    /// Unix seconds.
    pub at: u64,
    pub provider: String,
    pub user: UserId,
    pub project: Option<ProjectId>,
    pub thread: Option<ThreadId>,
    pub conversation: String,
    pub duration_ms: u64,
    pub usage: Usage,
}

/// Which records to sum.
#[derive(Debug, Clone, Default)]
pub struct UsageFilter {
    /// Unix seconds; records at or after it.
    pub since: u64,
    pub user: Option<UserId>,
    pub project: Option<ProjectId>,
}

impl UsageFilter {
    pub fn matches(&self, r: &UsageRecord) -> bool {
        r.at >= self.since
            && self.user.as_ref().map_or(true, |u| &r.user == u)
            && self.project.map_or(true, |p| r.project == Some(p))
    }
}

pub trait UsageStore: Send + Sync {
    fn record(&self, record: &UsageRecord);
    fn records(&self, filter: &UsageFilter) -> Vec<UsageRecord>;
    /// Keeps the last plan limits across restarts.
    fn save_limits(&self, _limits: &PlanLimits) {}
    fn load_limits(&self) -> Option<PlanLimits> {
        None
    }
}

#[derive(Default)]
pub struct InMemoryUsage {
    records: Mutex<Vec<UsageRecord>>,
}

impl UsageStore for InMemoryUsage {
    fn record(&self, record: &UsageRecord) {
        self.records.lock().unwrap().push(record.clone());
    }

    fn records(&self, filter: &UsageFilter) -> Vec<UsageRecord> {
        let records = self.records.lock().unwrap();
        records
            .iter()
            .filter(|r| filter.matches(r))
            .cloned()
            .collect()
    }
}

/// Sums of a set of calls.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Totals {
    pub calls: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub cost_usd: f64,
    pub duration_ms: u64,
}

impl Totals {
    fn add(&mut self, r: &UsageRecord) {
        self.calls += 1;
        self.input_tokens += r.usage.input_tokens;
        self.output_tokens += r.usage.output_tokens;
        self.cache_read_tokens += r.usage.cache_read_tokens;
        self.cache_write_tokens += r.usage.cache_write_tokens;
        self.cost_usd += r.usage.cost_usd.unwrap_or(0.0);
        self.duration_ms += r.duration_ms;
    }

    pub fn of<'a>(records: impl IntoIterator<Item = &'a UsageRecord>) -> Self {
        let mut t = Self::default();
        records.into_iter().for_each(|r| t.add(r));
        t
    }
}

/// Totals over one period, overall and per provider.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Period {
    pub total: Totals,
    pub by_provider: BTreeMap<String, Totals>,
}

/// What the settings window shows.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct UsageSummary {
    pub today: Period,
    pub week: Period,
    pub month: Period,
    pub limits: Option<PlanLimits>,
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Records usage and sums it.
pub struct UsageService {
    store: std::sync::Arc<dyn UsageStore>,
    limits: Mutex<Option<PlanLimits>>,
}

impl UsageService {
    pub fn new(store: std::sync::Arc<dyn UsageStore>) -> Self {
        let limits = store.load_limits();
        Self {
            store,
            limits: Mutex::new(limits),
        }
    }

    pub fn record(&self, record: UsageRecord) {
        self.store.record(&record);
    }

    pub fn set_limits(&self, limits: PlanLimits) {
        self.store.save_limits(&limits);
        *self.limits.lock().unwrap() = Some(limits);
    }

    pub fn limits(&self) -> Option<PlanLimits> {
        self.limits.lock().unwrap().clone()
    }

    pub fn records(&self, filter: &UsageFilter) -> Vec<UsageRecord> {
        self.store.records(filter)
    }

    /// Today (UTC day), the last 7 and the last 30 days, optionally for one user.
    pub fn summary(&self, user: Option<&UserId>, at: u64) -> UsageSummary {
        const DAY: u64 = 86_400;
        let month = self.store.records(&UsageFilter {
            since: at.saturating_sub(30 * DAY),
            user: user.cloned(),
            project: None,
        });
        let period = |since: u64| {
            let rows: Vec<&UsageRecord> = month.iter().filter(|r| r.at >= since).collect();
            let mut by_provider: BTreeMap<String, Totals> = BTreeMap::new();
            for r in &rows {
                by_provider.entry(r.provider.clone()).or_default().add(r);
            }
            Period {
                total: Totals::of(rows.iter().copied()),
                by_provider,
            }
        };
        UsageSummary {
            today: period(at - at % DAY),
            week: period(at.saturating_sub(7 * DAY)),
            month: period(at.saturating_sub(30 * DAY)),
            limits: self.limits(),
        }
    }
}

/// List price in US dollars per million tokens: input, output, cache read, cache write.
/// Used for the Claude API, whose responses carry tokens but no cost.
fn price(model: &str) -> Option<(f64, f64, f64, f64)> {
    let (input, output, read) = match model {
        m if m.starts_with("claude-fable-5-2") || m.starts_with("claude-mythos-5-2") => {
            (8.0, 40.0, 0.20)
        }
        m if m.starts_with("claude-fable-5") || m.starts_with("claude-mythos-5") => {
            (10.0, 50.0, 1.0)
        }
        m if m.starts_with("claude-opus-5-5") => (4.0, 20.0, 0.20),
        m if m.starts_with("claude-opus") => (5.0, 25.0, 0.50),
        m if m.starts_with("claude-sonnet-5-5") => (2.0, 10.0, 0.10),
        m if m.starts_with("claude-sonnet-5") => (2.0, 10.0, 0.20),
        m if m.starts_with("claude-sonnet") => (3.0, 15.0, 0.30),
        m if m.starts_with("claude-haiku-5-5") => (0.10, 0.50, 0.01),
        m if m.starts_with("claude-haiku") => (1.0, 5.0, 0.10),
        _ => return None,
    };
    Some((input, output, read, input * 1.25))
}

/// The list-price cost of a Claude API call, when the model is known.
pub fn api_cost(usage: &Usage) -> Option<f64> {
    let (i, o, r, w) = price(usage.model.as_deref()?)?;
    let m = 1_000_000.0;
    Some(
        usage.input_tokens as f64 * i / m
            + usage.output_tokens as f64 * o / m
            + usage.cache_read_tokens as f64 * r / m
            + usage.cache_write_tokens as f64 * w / m,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn rec(at: u64, provider: &str, user: &str, tokens: u64, cost: Option<f64>) -> UsageRecord {
        UsageRecord {
            at,
            provider: provider.into(),
            user: UserId::new(user),
            project: None,
            thread: None,
            conversation: "c".into(),
            duration_ms: 100,
            usage: Usage {
                input_tokens: tokens,
                output_tokens: tokens,
                cost_usd: cost,
                ..Usage::default()
            },
        }
    }

    #[test]
    fn sums_per_period_provider_and_user() {
        let svc = UsageService::new(Arc::new(InMemoryUsage::default()));
        let now = 100 * 86_400 + 3_600;
        svc.record(rec(now - 60, "claude-cli", "owner", 10, Some(0.5)));
        svc.record(rec(now - 2 * 86_400, "anthropic", "owner", 20, Some(1.0)));
        svc.record(rec(
            now - 20 * 86_400,
            "openai-compatible",
            "owner",
            5,
            None,
        ));
        svc.record(rec(now - 60, "claude-cli", "kid", 1, Some(0.1)));
        svc.record(rec(now - 40 * 86_400, "anthropic", "owner", 99, Some(9.0)));

        let s = svc.summary(Some(&UserId::new("owner")), now);
        assert_eq!(s.today.total.calls, 1);
        assert_eq!(s.week.total.calls, 2);
        assert_eq!(s.week.total.cost_usd, 1.5);
        assert_eq!(s.month.total.input_tokens, 35);
        assert_eq!(s.month.by_provider["openai-compatible"].cost_usd, 0.0);
        assert_eq!(svc.summary(None, now).today.total.calls, 2);
    }

    #[test]
    fn prices_claude_api_calls() {
        let u = Usage {
            model: Some("claude-opus-5-5".into()),
            input_tokens: 1_000_000,
            output_tokens: 100_000,
            ..Usage::default()
        };
        assert!((api_cost(&u).unwrap() - 6.0).abs() < 1e-9);
        assert_eq!(api_cost(&Usage::default()), None);
    }
}
