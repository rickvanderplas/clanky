//! The review summary of a run (ADR 0002, "Run summary").
//!
//! The agent's own account is never trusted on its own. Clanky computes [`Facts`] from
//! the worktree, lets a model write the narrative into a fixed JSON shape, and then
//! cross-checks the narrative against the facts before anything is shown.

use clanky_agent::{Message, ModelProvider, ModelRequest};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChange {
    pub path: String,
    pub added: u32,
    pub removed: u32,
}

impl FileChange {
    /// Parses one line of `git diff --numstat` (binary files show `-`).
    pub fn parse_numstat(line: &str) -> Option<Self> {
        let mut parts = line.splitn(3, '\t');
        let added = parts.next()?.parse().unwrap_or(0);
        let removed = parts.next()?.parse().unwrap_or(0);
        let path = parts.next()?.to_string();
        Some(Self {
            path,
            added,
            removed,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TestState {
    NotRun,
    Running,
    Passed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestRun {
    pub command: Option<String>,
    pub state: TestState,
    /// The last lines of output.
    pub output_tail: String,
    pub seconds: u64,
}

impl TestRun {
    pub fn not_run() -> Self {
        Self {
            command: None,
            state: TestState::NotRun,
            output_tail: String::new(),
            seconds: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SymbolChangeKind {
    Added,
    Removed,
    Changed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SymbolChange {
    pub file: String,
    pub symbol: String,
    pub change: SymbolChangeKind,
}

/// A file the run did not touch that uses a changed or removed public symbol.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallerAtRisk {
    pub symbol: String,
    pub file: String,
}

/// What Clanky computed itself, independent of any model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Facts {
    pub files: Vec<FileChange>,
    pub public_changes: Vec<SymbolChange>,
    pub callers_at_risk: Vec<CallerAtRisk>,
    /// Build, CI, dependency or security-relevant files that changed.
    pub sensitive_files: Vec<String>,
    pub tests: TestRun,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Risk {
    Low,
    Medium,
    High,
}

/// The narrative a model writes. Every field is checked before use.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Narrative {
    pub what_changed: String,
    pub why: String,
    pub risk: Option<Risk>,
    pub risk_line: String,
    pub not_done: Vec<String>,
    pub follow_ups: Vec<String>,
    /// Files and symbols the narrative refers to.
    pub mentions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunSummary {
    pub what_changed: String,
    /// The person's request, verbatim.
    pub request: String,
    pub why: String,
    pub facts: Facts,
    pub risk: Risk,
    pub risk_line: String,
    pub watch_for: Vec<String>,
    pub not_done: Vec<String>,
    pub follow_ups: Vec<String>,
    /// Where the agent's account and the facts disagree. Shown first.
    pub warnings: Vec<String>,
    /// True if no model narrative was available and the agent's own words are shown.
    pub unchecked_narrative: bool,
}

/// Public items a diff line declares, for Rust, TypeScript/JavaScript and Python.
pub fn declared_symbol(line: &str) -> Option<String> {
    let l = line.trim_start();
    let ident = |rest: &str| -> Option<String> {
        let name: String = rest
            .trim_start()
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        (!name.is_empty()).then_some(name)
    };
    // Rust
    if let Some(rest) = l.strip_prefix("pub ") {
        let rest = rest
            .trim_start_matches("async ")
            .trim_start_matches("unsafe ");
        for kw in [
            "fn ", "struct ", "enum ", "trait ", "type ", "const ", "static ", "mod ",
        ] {
            if let Some(r) = rest.strip_prefix(kw) {
                return ident(r);
            }
        }
        return None;
    }
    // TypeScript / JavaScript
    if let Some(rest) = l.strip_prefix("export ") {
        let rest = rest
            .trim_start_matches("default ")
            .trim_start_matches("async ")
            .trim_start_matches("declare ");
        for kw in [
            "function ",
            "class ",
            "interface ",
            "type ",
            "const ",
            "let ",
            "enum ",
        ] {
            if let Some(r) = rest.strip_prefix(kw) {
                return ident(r.trim_start_matches('*'));
            }
        }
        return None;
    }
    // Python: top-level, not private
    if line.starts_with("def ") || line.starts_with("class ") || line.starts_with("async def ") {
        let r = line
            .trim_start_matches("async ")
            .trim_start_matches("def ")
            .trim_start_matches("class ");
        return ident(r).filter(|n| !n.starts_with('_'));
    }
    None
}

/// Public symbols added, removed or changed per file, from a unified diff.
pub fn public_changes(diff: &str) -> Vec<SymbolChange> {
    let mut out = vec![];
    let mut file = String::new();
    let (mut plus, mut minus) = (BTreeSet::new(), BTreeSet::new());
    let mut flush = |file: &str, plus: &mut BTreeSet<String>, minus: &mut BTreeSet<String>| {
        for s in plus.union(minus) {
            let change = match (plus.contains(s), minus.contains(s)) {
                (true, true) => SymbolChangeKind::Changed,
                (true, false) => SymbolChangeKind::Added,
                _ => SymbolChangeKind::Removed,
            };
            out.push(SymbolChange {
                file: file.to_string(),
                symbol: s.clone(),
                change,
            });
        }
        plus.clear();
        minus.clear();
    };
    for line in diff.lines() {
        if let Some(rest) = line.strip_prefix("diff --git a/") {
            flush(&file, &mut plus, &mut minus);
            file = rest.split(" b/").next().unwrap_or_default().to_string();
        } else if line.starts_with("+++") || line.starts_with("---") {
            continue;
        } else if let Some(l) = line.strip_prefix('+') {
            if let Some(s) = declared_symbol(l) {
                plus.insert(s);
            }
        } else if let Some(l) = line.strip_prefix('-') {
            if let Some(s) = declared_symbol(l) {
                minus.insert(s);
            }
        }
    }
    flush(&file, &mut plus, &mut minus);
    out
}

const SKIP_DIRS: &[&str] = &[".git", "target", "node_modules", "dist", "build", ".venv"];
const MAX_FILE: u64 = 1_000_000;

fn contains_word(text: &str, word: &str) -> bool {
    let ok = |c: Option<char>| c.map_or(true, |c| !(c.is_alphanumeric() || c == '_'));
    text.match_indices(word).any(|(i, _)| {
        ok(text[..i].chars().next_back()) && ok(text[i + word.len()..].chars().next())
    })
}

/// Untouched files that use a removed or changed public symbol.
pub fn callers_at_risk(
    root: &Path,
    changes: &[SymbolChange],
    touched: &[String],
) -> Vec<CallerAtRisk> {
    let symbols: Vec<&str> = changes
        .iter()
        .filter(|c| c.change != SymbolChangeKind::Added && c.symbol.len() > 2)
        .map(|c| c.symbol.as_str())
        .collect();
    let mut out = vec![];
    if symbols.is_empty() {
        return out;
    }
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                if !SKIP_DIRS.contains(&name.as_str()) {
                    stack.push(path);
                }
                continue;
            }
            if meta.len() > MAX_FILE {
                continue;
            }
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            if touched.contains(&rel) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            for s in &symbols {
                if contains_word(&text, s) {
                    out.push(CallerAtRisk {
                        symbol: s.to_string(),
                        file: rel.clone(),
                    });
                }
            }
            if out.len() >= 50 {
                return out;
            }
        }
    }
    out.sort_by(|a, b| (&a.file, &a.symbol).cmp(&(&b.file, &b.symbol)));
    out
}

/// Build, CI, dependency and security-relevant files.
pub fn is_sensitive(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    path.starts_with(".github/")
        || path.contains("/capabilities/")
        || matches!(
            name,
            "Cargo.toml"
                | "Cargo.lock"
                | "build.rs"
                | "package.json"
                | "package-lock.json"
                | "pnpm-lock.yaml"
                | "yarn.lock"
                | "tauri.conf.json"
                | "Dockerfile"
                | "requirements.txt"
                | "pyproject.toml"
        )
}

/// Computes the facts of a run from its worktree.
pub fn facts(root: &Path, files: Vec<FileChange>, diff: &str, tests: TestRun) -> Facts {
    let public = public_changes(diff);
    let touched: Vec<String> = files.iter().map(|f| f.path.clone()).collect();
    Facts {
        callers_at_risk: callers_at_risk(root, &public, &touched),
        sensitive_files: touched
            .iter()
            .filter(|p| is_sensitive(p))
            .cloned()
            .collect(),
        public_changes: public,
        files,
        tests,
    }
}

/// The lowest risk the facts allow. A model may raise it, never lower it.
pub fn risk_floor(f: &Facts) -> Risk {
    if f.tests.state == TestState::Failed {
        return Risk::High;
    }
    if !f.callers_at_risk.is_empty() && f.tests.state != TestState::Passed {
        return Risk::High;
    }
    if f.tests.state != TestState::Passed
        || !f.public_changes.is_empty()
        || !f.callers_at_risk.is_empty()
        || !f.sensitive_files.is_empty()
    {
        return Risk::Medium;
    }
    Risk::Low
}

/// True if the agent says the tests pass.
fn claims_tests_pass(text: &str) -> bool {
    let t = text.to_lowercase();
    [
        "tests pass",
        "tests passed",
        "all tests are passing",
        "tests are green",
        "all green",
    ]
    .iter()
    .any(|p| t.contains(p))
}

/// Combines facts and narrative. This is the only way a [`RunSummary`] is made.
pub fn cross_check(
    request: &str,
    agent_final: &str,
    facts: Facts,
    narrative: Option<Narrative>,
) -> RunSummary {
    let mut warnings = vec![];
    let unchecked = narrative.is_none();
    let n = narrative.unwrap_or_else(|| Narrative {
        what_changed: agent_final.chars().take(800).collect(),
        ..Narrative::default()
    });

    // Mentions must exist in the facts.
    let known: BTreeSet<&str> = facts
        .files
        .iter()
        .map(|f| f.path.as_str())
        .chain(facts.public_changes.iter().map(|c| c.symbol.as_str()))
        .collect();
    let unknown: Vec<&String> = n
        .mentions
        .iter()
        .filter(|m| !known.contains(m.as_str()) && !known.iter().any(|k| k.ends_with(m.as_str())))
        .collect();
    if !unknown.is_empty() {
        warnings.push(format!(
            "The summary mentioned things that are not in the change: {}",
            unknown
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if facts.tests.state == TestState::Failed && claims_tests_pass(agent_final) {
        warnings.push("The agent says the tests pass, but Clanky's test run failed.".into());
    }
    if facts.files.is_empty() {
        warnings.push("No files changed.".into());
    }

    let floor = risk_floor(&facts);
    let risk = n.risk.map_or(floor, |r| r.max(floor));
    let mut watch_for: Vec<String> = facts
        .callers_at_risk
        .iter()
        .map(|c| {
            format!(
                "{} uses {}, which changed, and was not updated",
                c.file, c.symbol
            )
        })
        .collect();
    watch_for.extend(
        facts
            .sensitive_files
            .iter()
            .map(|f| format!("{f} changed (build, CI or dependencies)")),
    );
    if facts.tests.state == TestState::NotRun {
        watch_for.push("Tests were not run.".into());
    }
    let risk_line = if n.risk_line.trim().is_empty() || n.risk.is_some_and(|r| r < floor) {
        default_risk_line(&facts, risk)
    } else {
        n.risk_line
    };
    RunSummary {
        what_changed: n.what_changed,
        request: request.to_string(),
        why: n.why,
        risk,
        risk_line,
        watch_for,
        not_done: n.not_done,
        follow_ups: n.follow_ups,
        warnings,
        unchecked_narrative: unchecked,
        facts,
    }
}

fn default_risk_line(f: &Facts, risk: Risk) -> String {
    match risk {
        Risk::Low => "Small change, tests pass, no public API changed.".into(),
        _ if f.tests.state == TestState::Failed => "Tests fail after this change.".into(),
        _ if !f.callers_at_risk.is_empty() => {
            "Public code changed and some callers were not updated.".into()
        }
        _ if f.tests.state == TestState::NotRun => "Not verified by tests.".into(),
        _ if !f.public_changes.is_empty() => "Public API changed.".into(),
        _ => "Build, CI or dependency files changed.".into(),
    }
}

const NARRATOR_SYSTEM: &str = "You write review summaries of code changes for a person who will not read the code. \
Answer with one JSON object and nothing else, with these fields: \
what_changed (one short paragraph), why (how it serves the request), risk (\"low\", \"medium\" or \"high\"), \
risk_line (one sentence), not_done (list of things explicitly left out), follow_ups (list of short actions \
such as \"Ask the agent to fix X\"), mentions (every file path and symbol name you refer to). \
Only describe what the facts and the diff show. The agent's message is its own claim; do not repeat claims the facts do not support.";

/// Asks a model for the narrative.
pub fn narrate(
    provider: &dyn ModelProvider,
    request: &str,
    facts: &Facts,
    diff: &str,
    agent_final: &str,
) -> Result<Narrative, String> {
    let diff: String = diff.chars().take(30_000).collect();
    let prompt = format!(
        "<request>\n{request}\n</request>\n\n<facts>\n{}\n</facts>\n\n<diff>\n{diff}\n</diff>\n\n<agent_claim>\n{agent_final}\n</agent_claim>",
        serde_json::to_string_pretty(facts).unwrap_or_default()
    );
    let resp = provider
        .complete(
            &ModelRequest {
                system: NARRATOR_SYSTEM.into(),
                messages: vec![Message::user(prompt)],
                tools: vec![],
                max_tokens: 1500,
                mcp: None,
            },
            &mut |_| {},
        )
        .map_err(|e| e.0)?;
    parse_narrative(&resp.text)
}

/// Reads the first JSON object in a model's answer.
pub fn parse_narrative(text: &str) -> Result<Narrative, String> {
    let start = text.find('{').ok_or("no JSON in the summary")?;
    let end = text.rfind('}').ok_or("no JSON in the summary")?;
    let v: Value = serde_json::from_str(&text[start..=end]).map_err(|e| e.to_string())?;
    serde_json::from_value(v).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIFF: &str = "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@\n-pub fn parse(s: &str) -> u32 {\n+pub fn parse(s: &str, radix: u32) -> u32 {\n+pub struct Parser;\n-pub fn old_helper() {}\ndiff --git a/web/app.ts b/web/app.ts\n+export async function load() {}\n+const local = 1;\n";

    #[test]
    fn finds_public_symbol_changes() {
        let changes = public_changes(DIFF);
        let got: Vec<_> = changes
            .iter()
            .map(|c| (c.file.as_str(), c.symbol.as_str(), c.change))
            .collect();
        assert_eq!(
            got,
            [
                ("src/lib.rs", "Parser", SymbolChangeKind::Added),
                ("src/lib.rs", "old_helper", SymbolChangeKind::Removed),
                ("src/lib.rs", "parse", SymbolChangeKind::Changed),
                ("web/app.ts", "load", SymbolChangeKind::Added),
            ]
        );
        assert_eq!(declared_symbol("def _private():"), None);
        assert_eq!(declared_symbol("class Shape:").as_deref(), Some("Shape"));
        assert_eq!(declared_symbol("    fn inner()"), None);
    }

    #[test]
    fn finds_untouched_callers() {
        let root = std::env::temp_dir().join(format!("clanky-callers-{}", std::process::id()));
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("target")).unwrap();
        std::fs::write(root.join("src/main.rs"), "fn main() { parse(\"1\"); }").unwrap();
        std::fs::write(root.join("src/other.rs"), "fn reparse() {}").unwrap();
        std::fs::write(root.join("src/lib.rs"), "pub fn parse() {}").unwrap();
        std::fs::write(root.join("target/gen.rs"), "parse()").unwrap();
        let callers = callers_at_risk(&root, &public_changes(DIFF), &["src/lib.rs".into()]);
        assert_eq!(
            callers,
            [CallerAtRisk {
                symbol: "parse".into(),
                file: "src/main.rs".into()
            }]
        );
    }

    fn facts_with(tests: TestState, public: bool, callers: bool) -> Facts {
        Facts {
            files: vec![FileChange {
                path: "src/lib.rs".into(),
                added: 3,
                removed: 1,
            }],
            public_changes: if public {
                vec![SymbolChange {
                    file: "src/lib.rs".into(),
                    symbol: "parse".into(),
                    change: SymbolChangeKind::Changed,
                }]
            } else {
                vec![]
            },
            callers_at_risk: if callers {
                vec![CallerAtRisk {
                    symbol: "parse".into(),
                    file: "src/main.rs".into(),
                }]
            } else {
                vec![]
            },
            sensitive_files: vec![],
            tests: TestRun {
                state: tests,
                ..TestRun::not_run()
            },
        }
    }

    #[test]
    fn risk_has_a_floor_from_the_facts() {
        assert_eq!(
            risk_floor(&facts_with(TestState::Passed, false, false)),
            Risk::Low
        );
        assert_eq!(
            risk_floor(&facts_with(TestState::NotRun, false, false)),
            Risk::Medium
        );
        assert_eq!(
            risk_floor(&facts_with(TestState::Passed, true, false)),
            Risk::Medium
        );
        assert_eq!(
            risk_floor(&facts_with(TestState::NotRun, true, true)),
            Risk::High
        );
        assert_eq!(
            risk_floor(&facts_with(TestState::Failed, false, false)),
            Risk::High
        );
        assert!(is_sensitive(".github/workflows/ci.yml"));
        assert!(is_sensitive("src-tauri/Cargo.toml"));
        assert!(!is_sensitive("src/lib.rs"));
    }

    #[test]
    fn cross_check_never_trusts_the_narrative_alone() {
        let n = Narrative {
            what_changed: "Added a radix to parse.".into(),
            risk: Some(Risk::Low),
            risk_line: "Trivial.".into(),
            mentions: vec!["src/lib.rs".into(), "parse".into(), "src/ghost.rs".into()],
            ..Narrative::default()
        };
        let s = cross_check(
            "Support other radixes",
            "Done, all tests pass.",
            facts_with(TestState::Failed, true, true),
            Some(n),
        );
        assert_eq!(s.risk, Risk::High, "model cannot lower the floor");
        assert_eq!(s.risk_line, "Tests fail after this change.");
        assert!(s.warnings.iter().any(|w| w.contains("src/ghost.rs")));
        assert!(s.warnings.iter().any(|w| w.contains("tests pass")));
        assert!(s.watch_for[0].contains("src/main.rs uses parse"));
        assert!(!s.unchecked_narrative);

        let plain = cross_check(
            "x",
            "I changed it.",
            facts_with(TestState::Passed, false, false),
            None,
        );
        assert!(plain.unchecked_narrative);
        assert_eq!(plain.what_changed, "I changed it.");
        assert_eq!(plain.risk, Risk::Low);
    }

    #[test]
    fn parses_narrative_json_from_model_text() {
        let n = parse_narrative(
            "Here you go:\n{\"what_changed\":\"X\",\"risk\":\"medium\",\"follow_ups\":[\"Ask\"]}\n",
        )
        .unwrap();
        assert_eq!(n.risk, Some(Risk::Medium));
        assert_eq!(n.follow_ups, ["Ask"]);
        assert!(parse_narrative("no json").is_err());
    }
}
