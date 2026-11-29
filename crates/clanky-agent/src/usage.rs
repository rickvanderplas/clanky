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

/// Totals of one day, for the cost-per-day chart.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Day {
    /// Unix seconds of local midnight.
    pub start: u64,
    pub totals: Totals,
}

/// One row of a breakdown table.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Row {
    /// Provider, model, project or thread name.
    pub label: String,
    /// A second line, e.g. the model, or the agent a thread ran on.
    pub detail: String,
    /// Provider of the row when it has one, so the UI can tell API-equivalent and local rows apart.
    pub provider: Option<String>,
    pub totals: Totals,
}

/// The settings window's usage page for one period.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct UsageReport {
    pub days: u32,
    pub totals: Totals,
    /// One entry per day, oldest first.
    pub daily: Vec<Day>,
    pub by_model: Vec<Row>,
    pub by_project: Vec<Row>,
    pub by_thread: Vec<Row>,
    pub limits: Option<PlanLimits>,
}

/// Label, detail and provider of a breakdown row.
type RowKey = (String, String, Option<String>);

/// Names for the breakdown tables: a project's name, a thread's title and its agent.
pub trait UsageNames: Send + Sync {
    fn project(&self, id: ProjectId) -> Option<String>;
    fn thread(&self, id: ThreadId) -> Option<(String, String)>;
}

/// How the UI names a provider.
pub fn provider_name(id: &str) -> &str {
    match id {
        "claude-cli" => "Claude Code",
        "anthropic" => "Claude API",
        "openai-compatible" => "Local model",
        other => other,
    }
}

/// Records usage and sums it.
pub struct UsageService {
    store: std::sync::Arc<dyn UsageStore>,
    limits: Mutex<Option<PlanLimits>>,
    names: Mutex<Option<std::sync::Arc<dyn UsageNames>>>,
}

impl UsageService {
    pub fn new(store: std::sync::Arc<dyn UsageStore>) -> Self {
        let limits = store.load_limits();
        Self {
            store,
            limits: Mutex::new(limits),
            names: Mutex::new(None),
        }
    }

    pub fn set_names(&self, names: std::sync::Arc<dyn UsageNames>) {
        *self.names.lock().unwrap() = Some(names);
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

impl UsageService {
    /// The last `days` days (1 = today), with days starting at local midnight:
    /// `utc_offset` is the local offset from UTC in seconds.
    pub fn report(&self, days: u32, at: u64, utc_offset: i64) -> UsageReport {
        const DAY: i64 = 86_400;
        let days = days.clamp(1, 366);
        let local = at as i64 + utc_offset;
        let today = local - local.rem_euclid(DAY) - utc_offset;
        let first = today - (days as i64 - 1) * DAY;
        let rows = self.store.records(&UsageFilter {
            since: first.max(0) as u64,
            ..UsageFilter::default()
        });
        let mut daily: Vec<Day> = (0..days as i64)
            .map(|i| Day {
                start: (first + i * DAY).max(0) as u64,
                totals: Totals::default(),
            })
            .collect();
        for r in &rows {
            let i = ((r.at as i64 - first) / DAY) as usize;
            if let Some(d) = daily.get_mut(i) {
                d.totals.add(r);
            }
        }
        let names = self.names.lock().unwrap().clone();
        let group = |key: &dyn Fn(&UsageRecord) -> RowKey| {
            let mut map: BTreeMap<RowKey, Totals> = BTreeMap::new();
            for r in &rows {
                map.entry(key(r)).or_default().add(r);
            }
            let mut out: Vec<Row> = map
                .into_iter()
                .map(|((label, detail, provider), totals)| Row {
                    label,
                    detail,
                    provider,
                    totals,
                })
                .collect();
            out.sort_by(|a, b| {
                b.totals
                    .cost_usd
                    .total_cmp(&a.totals.cost_usd)
                    .then(b.totals.calls.cmp(&a.totals.calls))
            });
            out
        };
        let by_model = group(&|r| {
            (
                provider_name(&r.provider).to_string(),
                r.usage.model.clone().unwrap_or_default(),
                Some(r.provider.clone()),
            )
        });
        let by_project = group(&|r| match r.project {
            Some(p) => (
                names
                    .as_ref()
                    .and_then(|n| n.project(p))
                    .unwrap_or_else(|| format!("Project {}", p.0)),
                String::new(),
                None,
            ),
            None => ("No project".into(), "Everyday chat".into(), None),
        });
        let by_thread = group(&|r| match r.thread {
            Some(t) => {
                let (title, agent) = names
                    .as_ref()
                    .and_then(|n| n.thread(t))
                    .unwrap_or_else(|| (format!("Thread {}", t.0), String::new()));
                (title, agent, None)
            }
            None => ("No thread".into(), "Chat with Clanky".into(), None),
        });
        UsageReport {
            days,
            totals: Totals::of(&rows),
            daily,
            by_model,
            by_project,
            by_thread,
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
    fn reports_days_and_breakdowns() {
        struct Names;
        impl UsageNames for Names {
            fn project(&self, _: ProjectId) -> Option<String> {
                Some("Clanky".into())
            }
            fn thread(&self, _: ThreadId) -> Option<(String, String)> {
                Some(("Tray icon".into(), "Codex".into()))
            }
        }
        let svc = UsageService::new(Arc::new(InMemoryUsage::default()));
        svc.set_names(Arc::new(Names));
        // 10:00 UTC on day 100; local time is UTC+1.
        let now = 100 * 86_400 + 10 * 3_600;
        let mut a = rec(now - 60, "claude-cli", "owner", 10, Some(0.5));
        a.project = Some(ProjectId(1));
        a.thread = Some(ThreadId(7));
        svc.record(a);
        // 23:30 UTC the day before is 00:30 local today.
        svc.record(rec(
            100 * 86_400 - 1_800,
            "anthropic",
            "owner",
            20,
            Some(1.0),
        ));
        svc.record(rec(now - 3 * 86_400, "anthropic", "owner", 5, Some(2.0)));

        let today = svc.report(1, now, 3_600);
        assert_eq!(today.daily.len(), 1);
        assert_eq!(today.totals.calls, 2);
        let week = svc.report(7, now, 3_600);
        assert_eq!(week.daily.len(), 7);
        assert_eq!(week.daily[6].totals.calls, 2);
        assert_eq!(week.daily[3].totals.cost_usd, 2.0);
        assert_eq!(week.by_model[0].label, "Claude API");
        assert_eq!(week.by_project.len(), 2);
        assert!(week.by_project.iter().any(|r| r.label == "Clanky"));
        assert!(week
            .by_thread
            .iter()
            .any(|r| r.label == "Tray icon" && r.detail == "Codex"));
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
