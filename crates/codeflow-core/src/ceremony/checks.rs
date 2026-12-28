//! `codeflow report checks` (TSK-1845): which checks stopped work, how often,
//! and what recorded test runs cost over a window.
//!
//! Reads the same refusals ledger via [`crate::ledger::refusal::read`] that the
//! ceremony report uses, and aggregates existing `run.json` gate records from
//! `<target>/codeflow-gate` and the `CodeFlow` home `gate-runs` folder without
//! adding any new recording. Read-only, no network, and never emits command
//! text, file paths or messages from the log.
//!
//! Every unjudged or never-recorded value is serialized as `"not known"` in
//! the field itself. Only `window.until` may be `null` (meaning no end date).

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::hooks::{rfc3339_from_unix, RepoInfo};
use crate::ledger::refusal;

/// Schema identifier of `codeflow report checks --json`.
pub const SCHEMA: &str = "checks/v1";
/// Numeric schema version of `codeflow report checks --json`.
pub const SCHEMA_VERSION: u32 = 1;
/// Default window length when `--since` is omitted.
pub const DEFAULT_DAYS: u64 = 14;
/// Window (seconds) in which a subsequent stop of the same rule counts as a repeat.
pub const REPEAT_WINDOW_SECS: u64 = 600;
/// Fixed prose for metrics that are unjudged or have no record.
pub const NOT_KNOWN: &str = "not known";
/// The rule row a stop counts under when its event names no rule, or its
/// rules are damaged (TSK-1845).
pub const RULE_NOT_NAMED: &str = "rule not named";

const RUN_FOLDER_LIMIT: usize = 100_000;

/// A value that is either recorded or explicitly `"not known"` in JSON.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KnownOrNot<T> {
    /// Observed from local records.
    Known(T),
    /// Unjudged, never recorded, or unreadable (`"not known"`).
    NotKnown,
}

impl<T: Serialize> Serialize for KnownOrNot<T> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Known(value) => value.serialize(serializer),
            Self::NotKnown => serializer.serialize_str(NOT_KNOWN),
        }
    }
}

/// Time window requested for `codeflow report checks`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChecksWindow {
    /// Trailing `days` days ending at the report clock time (default 14).
    LastDays(u64),
    /// UTC date window (`YYYY-MM-DD`), inclusive on both ends.
    Dates {
        /// First UTC day included.
        since: String,
        /// Optional last UTC day included.
        until: Option<String>,
    },
}

impl ChecksWindow {
    /// The default trailing 14-day window.
    #[must_use]
    pub const fn last_14_days() -> Self {
        Self::LastDays(DEFAULT_DAYS)
    }

    /// A UTC date window (`YYYY-MM-DD`), validating format and order.
    ///
    /// # Errors
    ///
    /// Returns a message when a date is malformed or `until` precedes `since`.
    pub fn dates(since: &str, until: Option<&str>) -> Result<Self, String> {
        super::check_date(since)?;
        calendar_day(since)?;
        if let Some(until) = until {
            super::check_date(until)?;
            calendar_day(until)?;
            if until < since {
                return Err(format!("--until {until} is before --since {since}"));
            }
        }
        Ok(Self::Dates {
            since: since.to_string(),
            until: until.map(str::to_string),
        })
    }

    /// The window's bounds at `now_secs`. A [`Self::Dates`] window made by
    /// [`Self::dates`] always reads; one built by hand with a day that does
    /// not read covers nothing, never all time.
    fn resolve(self, now_secs: u64) -> ResolvedWindow {
        match self {
            Self::LastDays(days) => {
                let start_secs = now_secs.saturating_sub(days.saturating_mul(86_400));
                let since = rfc3339_from_unix(start_secs);
                let heading = format!("last {days} days (from {since})");
                ResolvedWindow {
                    now_secs,
                    start_rfc3339: since.clone(),
                    end_rfc3339: None,
                    start_secs,
                    end_secs: None,
                    info: WindowInfo {
                        since,
                        until: None,
                        mode: WindowMode::Last14Days,
                    },
                    heading,
                }
            }
            Self::Dates { since, until } => {
                let start_rfc3339 = format!("{since}T00:00:00Z");
                let end_rfc3339 = until.as_ref().map(|day| format!("{day}T23:59:59Z"));
                // A day that does not read gives an empty window (start
                // after every time, end before it), never 1970 or no end.
                let start_secs = refusal::parse_rfc3339_secs(&start_rfc3339).unwrap_or(u64::MAX);
                let end_secs = end_rfc3339
                    .as_deref()
                    .map(|end| refusal::parse_rfc3339_secs(end).unwrap_or(0));
                let heading = match until {
                    Some(end) => format!("from {since} to {end}"),
                    None => format!("from {since}"),
                };
                ResolvedWindow {
                    now_secs,
                    start_rfc3339: start_rfc3339.clone(),
                    end_rfc3339: end_rfc3339.clone(),
                    start_secs,
                    end_secs,
                    info: WindowInfo {
                        since: start_rfc3339,
                        until: end_rfc3339,
                        mode: WindowMode::Dates,
                    },
                    heading,
                }
            }
        }
    }
}

/// Refuse a `YYYY-MM-DD` day that is no calendar day or lies outside the
/// years this report reads (1970 to 9999), naming it, so a wrong start never
/// becomes 1970 and a wrong end never removes the limit (TSK-1845).
fn calendar_day(day: &str) -> Result<(), String> {
    if refusal::parse_rfc3339_secs(&format!("{day}T00:00:00Z")).is_some() {
        Ok(())
    } else {
        Err(format!(
            "`{day}` is not a calendar date between 1970-01-01 and 9999-12-31"
        ))
    }
}

struct ResolvedWindow {
    /// The report clock time; a run that says it started later is not
    /// believed.
    now_secs: u64,
    start_rfc3339: String,
    end_rfc3339: Option<String>,
    start_secs: u64,
    end_secs: Option<u64>,
    info: WindowInfo,
    heading: String,
}

/// How the window was chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum WindowMode {
    /// Default trailing 14-day window.
    #[serde(rename = "last_14_days")]
    Last14Days,
    /// Explicit `--since` (and optional `--until`) UTC dates.
    #[serde(rename = "dates")]
    Dates,
}

/// Window metadata serialized in `checks/v1`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WindowInfo {
    /// RFC 3339 UTC start of the window (inclusive).
    pub since: String,
    /// RFC 3339 UTC end of the window (inclusive), or `null` when no end date.
    pub until: Option<String>,
    /// Whether the default 14-day window or explicit dates were used.
    pub mode: WindowMode,
}

/// Status of the refusals log for the requested window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RefusalStatus {
    /// Recording covered the full window.
    Counted,
    /// Recording began inside the window, or the log holds refusals but no
    /// marker of when recording began; earlier stops are not known and the
    /// counts are a floor.
    Partial,
    /// No valid entries exist in the refusals log.
    Empty,
    /// Recording began after the requested window ended.
    AfterWindow,
    /// The refusals log could not be read.
    Unreadable,
}

/// Enforcement surface classification for a plane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WhereKind {
    /// Git client hook (`pre-commit`, `commit-msg`, `pre-merge-commit`,
    /// `reference-transaction`, `pre-push`).
    Hook,
    /// Session guard (`git-guard`, `exec-guard`, `edit-guard`).
    Guard,
    /// Any other recorded plane name.
    Other,
}

impl WhereKind {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Hook => "hook",
            Self::Guard => "guard",
            Self::Other => "other",
        }
    }
}

/// Classify a recorded plane into hook, guard or other.
#[must_use]
pub fn classify_plane(plane: &str) -> WhereKind {
    match plane {
        "pre-commit" | "commit-msg" | "pre-merge-commit" | "reference-transaction" | "pre-push" => {
            WhereKind::Hook
        }
        "git-guard" | "exec-guard" | "edit-guard" => WhereKind::Guard,
        other if other.ends_with("-guard") => WhereKind::Guard,
        _ => WhereKind::Other,
    }
}

/// Per-rule summary row, ordered most frequent first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RuleRow {
    /// Blocking rule identifier.
    pub rule: String,
    /// Total stops attributed to this rule in the window.
    pub stops: usize,
    /// Surfaces where this rule stopped work (`hook`, `guard`, `other`).
    #[serde(rename = "where")]
    pub where_kinds: Vec<WhereKind>,
    /// Stops by plane name.
    pub planes: BTreeMap<String, usize>,
    /// Times this rule stopped work again within 10 minutes of its previous stop.
    pub repeats_within_10m: usize,
    /// Always `"not known"`.
    pub harm: &'static str,
    /// Always `"not known"`.
    pub last_real_find: &'static str,
    /// Always `"not known"`.
    pub stop_right: &'static str,
}

/// Refusals section of `checks/v1`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RefusalsSummary {
    /// Coverage state of the refusals ledger.
    pub status: RefusalStatus,
    /// When recording began (the earliest marker), or `"not known"` when the
    /// ledger holds no marker.
    pub recording_since: KnownOrNot<String>,
    /// Total stopped operations in the window (matches `report ceremony`), or `"not known"`.
    pub total_stops: KnownOrNot<usize>,
    /// Total stopped operations grouped by surface (`hook`, `guard`, `other`), or `"not known"`.
    pub by_where: KnownOrNot<BTreeMap<String, usize>>,
    /// Total stopped operations grouped by plane (matches `report ceremony`), or `"not known"`.
    pub by_plane: KnownOrNot<BTreeMap<String, usize>>,
    /// Count of broken lines skipped while reading the refusals ledger, or `"not known"`.
    pub broken_lines: KnownOrNot<usize>,
    /// Human-readable status notes (no paths, commands or log text).
    pub notes: Vec<String>,
    /// Per-rule breakdown, most frequent first, or `"not known"` when never recorded.
    pub rules: KnownOrNot<Vec<RuleRow>>,
}

/// Test run rollup for one gate mode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModeRuns {
    /// Gate mode (`full`, `essential`, `quick`, `other`).
    pub mode: String,
    /// Recorded runs in the window.
    pub runs: usize,
    /// Recorded failed runs in the window.
    pub failures: usize,
    /// Sum of recorded target durations in milliseconds, or `"not known"`
    /// when a run of this mode holds none.
    pub duration_ms: KnownOrNot<u64>,
}

/// Recorded test runs section of `checks/v1`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TestRunsSummary {
    /// Total recorded runs in the window (deduplicated by `run_id`), or `"not known"` when no record exists.
    pub runs: KnownOrNot<usize>,
    /// Total recorded failed runs in the window, or `"not known"` when no record exists.
    pub failures: KnownOrNot<usize>,
    /// Total recorded target duration in milliseconds, or `"not known"` when
    /// no record exists or a counted run holds no target durations.
    pub duration_ms: KnownOrNot<u64>,
    /// Breakdown by gate mode, or `"not known"` when no record exists.
    pub by_mode: KnownOrNot<Vec<ModeRuns>>,
    /// Count of unreadable or corrupt `run.json` files skipped.
    pub unreadable_records: usize,
    /// Readable runs left out because they hold no valid start time
    /// (`started_at`), so their day is not known.
    pub day_not_known: usize,
    /// Human-readable notes (no paths or file contents).
    pub notes: Vec<String>,
}

/// Explicit summary of metrics the logs do not capture.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NotKnown {
    /// Always `"not known"`.
    pub harm: &'static str,
    /// Always `"not known"`.
    pub last_real_find: &'static str,
    /// Always `"not known"`.
    pub stop_right: &'static str,
}

impl Default for NotKnown {
    fn default() -> Self {
        Self {
            harm: NOT_KNOWN,
            last_real_find: NOT_KNOWN,
            stop_right: NOT_KNOWN,
        }
    }
}

/// Complete `codeflow report checks` report (`checks/v1`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChecksReport {
    /// Schema identifier (`checks/v1`).
    pub schema: &'static str,
    /// Schema version (`1`).
    pub schema_version: u32,
    /// Window covered by the report.
    pub window: WindowInfo,
    /// Refusal counts and notes.
    pub refusals: RefusalsSummary,
    /// Recorded test runs and cost.
    pub test_runs: TestRunsSummary,
    /// Metrics explicitly marked `"not known"`.
    pub not_known: NotKnown,
    #[serde(skip)]
    heading: String,
}

/// Build the checks report for `repo_root` at the current UTC clock time.
#[must_use]
pub fn build(repo_root: &Path, window: ChecksWindow) -> ChecksReport {
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    let home = crate::registry::codeflow_home();
    build_with(repo_root, window, now_secs, home.as_deref())
}

/// Build the checks report with explicit clock time and `CodeFlow` home.
#[must_use]
pub fn build_with(
    repo_root: &Path,
    window: ChecksWindow,
    now_secs: u64,
    home: Option<&Path>,
) -> ChecksReport {
    let resolved = window.resolve(now_secs);
    let refusals = collect_refusals(repo_root, &resolved);
    let test_runs = collect_test_runs(repo_root, &resolved, home);
    ChecksReport {
        schema: SCHEMA,
        schema_version: SCHEMA_VERSION,
        window: resolved.info,
        refusals,
        test_runs,
        not_known: NotKnown::default(),
        heading: resolved.heading,
    }
}

#[derive(Default)]
struct RuleAcc {
    stops: usize,
    has_hook: bool,
    has_guard: bool,
    has_other: bool,
    planes: BTreeMap<String, usize>,
    repeats_within_10m: usize,
    last_secs: Option<u64>,
}

fn broken_lines_note(count: usize) -> String {
    if count == 1 {
        "1 broken line in the refusals log was skipped".to_string()
    } else {
        format!("{count} broken lines in the refusals log were skipped")
    }
}

fn day_not_known_note(count: usize) -> String {
    if count == 1 {
        "1 recorded test run holds no start time, so its day is not known and it is not counted".to_string()
    } else {
        format!("{count} recorded test runs hold no start time, so their day is not known and they are not counted")
    }
}

fn without_duration_note(count: usize) -> String {
    if count == 1 {
        "1 test run in this window holds no target durations, so the total time is not known".to_string()
    } else {
        format!("{count} test runs in this window hold no target durations, so the total time is not known")
    }
}

fn unreadable_runs_note(count: usize) -> String {
    if count == 1 {
        "1 unreadable test run record was skipped".to_string()
    } else {
        format!("{count} unreadable test run records were skipped")
    }
}

fn timestamp_lt(left: &str, right: &str) -> bool {
    match (
        refusal::parse_rfc3339_secs(left),
        refusal::parse_rfc3339_secs(right),
    ) {
        (Some(a), Some(b)) => a < b,
        _ => left < right,
    }
}

fn collect_refusals(repo_root: &Path, window: &ResolvedWindow) -> RefusalsSummary {
    let Ok(Some(info)) = RepoInfo::discover(repo_root) else {
        return unreadable_refusals();
    };
    let Ok(log) = refusal::read(&info.ledger_dir()) else {
        return unreadable_refusals();
    };

    // Only the marker dates the start of recording (`recording_started`;
    // `Log::since` is the earliest event of any kind and never a sign of
    // coverage). Without a marker, refusals that are present count as a
    // floor: the start is not known, so the window is never claimed in
    // full (TSK-1845).
    let marker = log.recording_started;
    if marker.is_none() && log.refusals.is_empty() {
        let mut notes =
            vec!["no entries in the refusals log (this clone has recorded none)".to_string()];
        if log.broken_lines > 0 {
            notes.push(broken_lines_note(log.broken_lines));
        }
        return RefusalsSummary {
            status: RefusalStatus::Empty,
            recording_since: KnownOrNot::NotKnown,
            total_stops: KnownOrNot::NotKnown,
            by_where: KnownOrNot::NotKnown,
            by_plane: KnownOrNot::NotKnown,
            broken_lines: KnownOrNot::Known(log.broken_lines),
            notes,
            rules: KnownOrNot::NotKnown,
        };
    }

    if let Some(since) = marker.as_deref().filter(|since| {
        window
            .end_rfc3339
            .as_deref()
            .is_some_and(|end| timestamp_lt(end, since))
    }) {
        let mut notes = vec![format!(
            "recording began at {since}, after this window; stops in this window are not known"
        )];
        if log.broken_lines > 0 {
            notes.push(broken_lines_note(log.broken_lines));
        }
        return RefusalsSummary {
            status: RefusalStatus::AfterWindow,
            recording_since: KnownOrNot::Known(since.to_string()),
            total_stops: KnownOrNot::NotKnown,
            by_where: KnownOrNot::NotKnown,
            by_plane: KnownOrNot::NotKnown,
            broken_lines: KnownOrNot::Known(log.broken_lines),
            notes,
            rules: KnownOrNot::NotKnown,
        };
    }

    let partial = marker
        .as_deref()
        .is_none_or(|since| timestamp_lt(&window.start_rfc3339, since));
    let (total_stops, by_where, by_plane, rules) = tally_refusals(&log.refusals, window);

    let mut notes = Vec::new();
    match marker.as_deref() {
        None => notes.push(
            "the refusals log holds no marker of when recording began, so that start is not known; these counts are a floor"
                .to_string(),
        ),
        Some(since) if partial => notes.push(format!(
            "recording began at {since}, inside the window; earlier stops are not known"
        )),
        Some(_) => {}
    }
    if log.broken_lines > 0 {
        notes.push(broken_lines_note(log.broken_lines));
    }
    if total_stops == 0 {
        notes.push("no stops recorded in this window".to_string());
    }

    RefusalsSummary {
        status: if partial {
            RefusalStatus::Partial
        } else {
            RefusalStatus::Counted
        },
        recording_since: marker.map_or(KnownOrNot::NotKnown, KnownOrNot::Known),
        total_stops: KnownOrNot::Known(total_stops),
        by_where: KnownOrNot::Known(by_where),
        by_plane: KnownOrNot::Known(by_plane),
        broken_lines: KnownOrNot::Known(log.broken_lines),
        notes,
        rules: KnownOrNot::Known(rules),
    }
}

type RefusalTallies = (
    usize,
    BTreeMap<String, usize>,
    BTreeMap<String, usize>,
    Vec<RuleRow>,
);

fn tally_refusals(refusals: &[refusal::Recorded], window: &ResolvedWindow) -> RefusalTallies {
    let mut total_stops = 0usize;
    let mut by_where: BTreeMap<String, usize> = BTreeMap::new();
    let mut by_plane: BTreeMap<String, usize> = BTreeMap::new();
    let mut by_rule: BTreeMap<String, RuleAcc> = BTreeMap::new();

    for recorded in refusals {
        if !refusal::in_window(
            &recorded.timestamp,
            &window.start_rfc3339,
            window.end_rfc3339.as_deref(),
        ) {
            continue;
        }
        total_stops += 1;
        let kind = classify_plane(&recorded.plane);
        *by_where.entry(kind.as_str().to_string()).or_insert(0) += 1;
        let plane_key = if recorded.plane.is_empty() {
            "unknown".to_string()
        } else {
            recorded.plane.clone()
        };
        *by_plane.entry(plane_key.clone()).or_insert(0) += 1;
        let at_secs = refusal::parse_rfc3339_secs(&recorded.timestamp);

        let not_named = recorded
            .rule_not_named
            .then(|| RULE_NOT_NAMED.to_string());
        for rule in recorded.rules.iter().chain(not_named.as_ref()) {
            let acc = by_rule.entry(rule.clone()).or_default();
            acc.stops += 1;
            match kind {
                WhereKind::Hook => acc.has_hook = true,
                WhereKind::Guard => acc.has_guard = true,
                WhereKind::Other => acc.has_other = true,
            }
            *acc.planes.entry(plane_key.clone()).or_insert(0) += 1;
            if let Some(secs) = at_secs {
                if acc
                    .last_secs
                    .is_some_and(|prev| secs.saturating_sub(prev) <= REPEAT_WINDOW_SECS)
                {
                    acc.repeats_within_10m += 1;
                }
                acc.last_secs = Some(secs);
            }
        }
    }

    let mut rules: Vec<RuleRow> = by_rule
        .into_iter()
        .map(|(rule, acc)| {
            let mut where_kinds = Vec::new();
            if acc.has_hook {
                where_kinds.push(WhereKind::Hook);
            }
            if acc.has_guard {
                where_kinds.push(WhereKind::Guard);
            }
            if acc.has_other {
                where_kinds.push(WhereKind::Other);
            }
            RuleRow {
                rule,
                stops: acc.stops,
                where_kinds,
                planes: acc.planes,
                repeats_within_10m: acc.repeats_within_10m,
                harm: NOT_KNOWN,
                last_real_find: NOT_KNOWN,
                stop_right: NOT_KNOWN,
            }
        })
        .collect();
    rules.sort_by(|a, b| {
        Reverse(a.stops)
            .cmp(&Reverse(b.stops))
            .then_with(|| Reverse(a.repeats_within_10m).cmp(&Reverse(b.repeats_within_10m)))
            .then_with(|| a.rule.cmp(&b.rule))
    });

    (total_stops, by_where, by_plane, rules)
}

fn unreadable_refusals() -> RefusalsSummary {
    RefusalsSummary {
        status: RefusalStatus::Unreadable,
        recording_since: KnownOrNot::NotKnown,
        total_stops: KnownOrNot::NotKnown,
        by_where: KnownOrNot::NotKnown,
        by_plane: KnownOrNot::NotKnown,
        broken_lines: KnownOrNot::NotKnown,
        notes: vec!["the refusals log could not be read".to_string()],
        rules: KnownOrNot::NotKnown,
    }
}

/// Minimal view of a `run.json` record: ignores command text, stdout, stderr,
/// error strings, paths and environment data.
#[derive(Deserialize)]
struct RawGateRun {
    #[serde(default)]
    run_id: Option<String>,
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    passed: Option<bool>,
    /// When the run started, as the gate recorded it (TSK-1845). Read as
    /// any value: one that is missing, not RFC 3339 or in the future leaves
    /// the run's day not known.
    #[serde(default)]
    started_at: Option<serde_json::Value>,
    #[serde(default)]
    outcomes: Option<Vec<RawTargetDuration>>,
    #[serde(default)]
    results: Option<Vec<RawTargetDuration>>,
}

#[derive(Deserialize)]
struct RawTargetDuration {
    /// Read as any value: a target without a whole number of milliseconds
    /// leaves its run's time not known, never 0.
    #[serde(default)]
    duration_ms: Option<serde_json::Value>,
}

impl RawGateRun {
    /// The run's total target time: `None` when no target list holds an
    /// entry, or an entry has no duration in whole milliseconds.
    fn duration_ms(&self) -> Option<u64> {
        let targets = [self.outcomes.as_deref(), self.results.as_deref()]
            .into_iter()
            .flatten()
            .find(|list| !list.is_empty())?;
        targets.iter().try_fold(0u64, |sum, target| {
            let ms = target.duration_ms.as_ref()?.as_u64()?;
            Some(sum.saturating_add(ms))
        })
    }

    /// When the run started, in epoch seconds, if it says so and that time
    /// is not after `now_secs`.
    fn started_secs(&self, now_secs: u64) -> Option<u64> {
        let text = self.started_at.as_ref()?.as_str()?;
        refusal::parse_rfc3339_secs(text).filter(|secs| *secs <= now_secs)
    }
}

/// Runs of one mode; `duration_ms` is `None` once a run without a known
/// time is counted.
struct ModeAcc {
    runs: usize,
    failures: usize,
    duration_ms: Option<u64>,
}

impl Default for ModeAcc {
    fn default() -> Self {
        Self {
            runs: 0,
            failures: 0,
            duration_ms: Some(0),
        }
    }
}

struct RunsAcc {
    seen_ids: BTreeSet<String>,
    runs: usize,
    failures: usize,
    duration_ms: u64,
    /// Runs in the window whose target time is not known.
    without_duration: usize,
    /// Readable runs whose day is not known: no valid `started_at`.
    day_not_known: usize,
    by_mode: BTreeMap<String, ModeAcc>,
    unreadable_records: usize,
    notes: Vec<String>,
}

fn normalize_mode(raw: Option<&str>) -> &'static str {
    match raw {
        Some("full") => "full",
        Some("essential") => "essential",
        Some("quick") => "quick",
        _ => "other",
    }
}

fn scan_run_root(anchor: &Path, relative: &str, window: &ResolvedWindow, acc: &mut RunsAcc) {
    let dir_path = anchor.join(relative);
    match crate::absence::proven_absent(&dir_path) {
        Ok(true) => return,
        Ok(false) => {}
        Err(_) => {
            acc.notes
                .push("a test run folder could not be read".to_string());
            return;
        }
    }
    let Ok(tree) = crate::contained::Tree::open(anchor) else {
        acc.notes
            .push("a test run folder could not be read".to_string());
        return;
    };
    let Ok(mut names) = tree.entries(relative, RUN_FOLDER_LIMIT) else {
        acc.notes
            .push("a test run folder could not be read".to_string());
        return;
    };
    names.sort();

    for name in names {
        let Some(folder) = name.to_str().map(str::to_string) else {
            acc.unreadable_records += 1;
            continue;
        };
        if folder == "leases" {
            continue;
        }
        record_run_folder(&tree, &dir_path, relative, &folder, window, acc);
    }
}

fn record_run_folder(
    tree: &crate::contained::Tree,
    dir_path: &Path,
    relative: &str,
    folder: &str,
    window: &ResolvedWindow,
    acc: &mut RunsAcc,
) {
    let run_file_path = dir_path.join(folder).join("run.json");
    match crate::absence::proven_absent(&run_file_path) {
        Ok(true) => return,
        Ok(false) => {}
        Err(_) => {
            acc.unreadable_records += 1;
            return;
        }
    }
    let file_rel = format!("{relative}/{folder}/run.json");
    let Ok(mut opened) = tree.open_regular(&file_rel) else {
        acc.unreadable_records += 1;
        return;
    };
    let Ok(bytes) = crate::nofollow::read_at_most(&mut opened, crate::board::FILE_LIMIT) else {
        acc.unreadable_records += 1;
        return;
    };
    let Ok(raw) = serde_json::from_slice::<RawGateRun>(&bytes) else {
        acc.unreadable_records += 1;
        return;
    };
    let Some(passed) = raw.passed else {
        acc.unreadable_records += 1;
        return;
    };
    let run_id = raw
        .run_id
        .clone()
        .filter(|id| !id.is_empty())
        .unwrap_or_else(|| folder.to_string());
    if !acc.seen_ids.insert(run_id) {
        return;
    }
    // The day of a run is the time the run recorded, never the file's
    // time, which a copy changes (TSK-1845).
    let Some(started) = raw.started_secs(window.now_secs) else {
        acc.day_not_known += 1;
        return;
    };
    if started < window.start_secs || window.end_secs.is_some_and(|end| started > end) {
        return;
    }
    let run_ms = raw.duration_ms();
    let mode = normalize_mode(raw.mode.as_deref());
    acc.runs += 1;
    if !passed {
        acc.failures += 1;
    }
    match run_ms {
        Some(ms) => acc.duration_ms = acc.duration_ms.saturating_add(ms),
        None => acc.without_duration += 1,
    }
    let entry = acc.by_mode.entry(mode.to_string()).or_default();
    entry.runs += 1;
    if !passed {
        entry.failures += 1;
    }
    entry.duration_ms = entry
        .duration_ms
        .zip(run_ms)
        .map(|(sum, ms)| sum.saturating_add(ms));
}

fn collect_test_runs(
    repo_root: &Path,
    window: &ResolvedWindow,
    home: Option<&Path>,
) -> TestRunsSummary {
    let mut acc = RunsAcc {
        seen_ids: BTreeSet::new(),
        runs: 0,
        failures: 0,
        duration_ms: 0,
        without_duration: 0,
        day_not_known: 0,
        by_mode: BTreeMap::new(),
        unreadable_records: 0,
        notes: Vec::new(),
    };

    if let Ok((anchor, target_relative)) = crate::testing::delivery::target_anchor(repo_root) {
        let relative = format!("{target_relative}/codeflow-gate");
        scan_run_root(&anchor, &relative, window, &mut acc);
    }
    if let Some(home_dir) = home {
        let relative = crate::testing::delivery::durable_relative(repo_root);
        scan_run_root(home_dir, &relative, window, &mut acc);
    }

    let mut by_mode = Vec::new();
    for mode in ["full", "essential", "quick", "other"] {
        if let Some(stats) = acc.by_mode.remove(mode) {
            by_mode.push(ModeRuns {
                mode: mode.to_string(),
                runs: stats.runs,
                failures: stats.failures,
                duration_ms: stats.duration_ms.map_or(KnownOrNot::NotKnown, KnownOrNot::Known),
            });
        }
    }

    if acc.unreadable_records > 0 {
        acc.notes.push(unreadable_runs_note(acc.unreadable_records));
    }
    if acc.day_not_known > 0 {
        acc.notes.push(day_not_known_note(acc.day_not_known));
    }
    if acc.without_duration > 0 {
        acc.notes.push(without_duration_note(acc.without_duration));
    }
    if acc.runs == 0 {
        if acc.unreadable_records == 0 && acc.day_not_known == 0 {
            acc.notes
                .push("no recorded gate test runs found in this window".to_string());
        }
        return TestRunsSummary {
            runs: KnownOrNot::NotKnown,
            failures: KnownOrNot::NotKnown,
            duration_ms: KnownOrNot::NotKnown,
            by_mode: KnownOrNot::NotKnown,
            unreadable_records: acc.unreadable_records,
            day_not_known: acc.day_not_known,
            notes: acc.notes,
        };
    }

    TestRunsSummary {
        runs: KnownOrNot::Known(acc.runs),
        failures: KnownOrNot::Known(acc.failures),
        duration_ms: if acc.without_duration == 0 {
            KnownOrNot::Known(acc.duration_ms)
        } else {
            KnownOrNot::NotKnown
        },
        by_mode: KnownOrNot::Known(by_mode),
        unreadable_records: acc.unreadable_records,
        day_not_known: acc.day_not_known,
        notes: acc.notes,
    }
}

/// Format milliseconds into compact human-readable duration text.
#[must_use]
pub fn format_duration_ms(ms: u64) -> String {
    if ms < 1_000 {
        return format!("{ms}ms");
    }
    if ms < 60_000 {
        let secs = ms / 1_000;
        let tenths = (ms % 1_000) / 100;
        return format!("{secs}.{tenths}s");
    }
    let total_secs = ms / 1_000;
    let hours = total_secs / 3_600;
    let mins = (total_secs % 3_600) / 60;
    let secs = total_secs % 60;
    if hours > 0 {
        format!("{hours}h {mins:02}m {secs:02}s")
    } else {
        format!("{mins}m {secs:02}s")
    }
}

impl fmt::Display for ChecksReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.block().as_str())
    }
}

impl ChecksReport {
    /// Render the report as a terminal-safe text block.
    #[must_use]
    pub fn block(&self) -> crate::git::TextBlock {
        let mut block = crate::git::TextBlock::new();
        let _ = self.write_block(&mut block);
        block
    }

    fn write_block(&self, f: &mut crate::git::TextBlock) -> fmt::Result {
        writeln!(f, "Checks report: {}", self.heading)?;
        writeln!(f)?;
        self.write_refusals(f)?;
        writeln!(f)?;
        self.write_test_runs(f)?;
        writeln!(f)?;
        writeln!(f, "Not known from the log")?;
        writeln!(f, "  Harm prevented: {}", self.not_known.harm)?;
        writeln!(f, "  Last real find: {}", self.not_known.last_real_find)?;
        writeln!(
            f,
            "  Whether each stop was right: {}",
            self.not_known.stop_right
        )
    }

    fn write_refusals(&self, f: &mut crate::git::TextBlock) -> fmt::Result {
        writeln!(f, "Refusals")?;
        match (&self.refusals.total_stops, &self.refusals.by_where) {
            (KnownOrNot::Known(total), KnownOrNot::Known(by_where)) if !by_where.is_empty() => {
                let parts: Vec<String> = by_where
                    .iter()
                    .map(|(where_kind, count)| format!("{where_kind} {count}"))
                    .collect();
                writeln!(f, "  Total stops in window: {total} ({})", parts.join(", "))?;
            }
            (KnownOrNot::Known(total), _) => {
                writeln!(f, "  Total stops in window: {total}")?;
            }
            (KnownOrNot::NotKnown, _) => {
                writeln!(f, "  Total stops in window: {NOT_KNOWN}")?;
            }
        }
        for note in &self.refusals.notes {
            writeln!(f, "  Note: {note}.")?;
        }
        if let KnownOrNot::Known(rules) = &self.refusals.rules {
            if !rules.is_empty() {
                writeln!(f)?;
                let rule_width = rules
                    .iter()
                    .map(|row| crate::git::display_text(&row.rule).len())
                    .max()
                    .unwrap_or(4)
                    .max(4);
                writeln!(
                    f,
                    "  {:<rule_width$}  {:>5}  {:<11}  {:>11}  {:<9}  {:<14}  {:<9}",
                    "rule",
                    "stops",
                    "where",
                    "repeat <=10m",
                    "harm",
                    "last real find",
                    "stop right"
                )?;
                for row in rules {
                    let where_text: Vec<&str> = row
                        .where_kinds
                        .iter()
                        .map(|kind| kind.as_str())
                        .collect();
                    let rule_text = crate::git::display_text(&row.rule);
                    writeln!(
                        f,
                        "  {:<rule_width$}  {:>5}  {:<11}  {:>11}  {:<9}  {:<14}  {:<9}",
                        rule_text,
                        row.stops,
                        where_text.join(", "),
                        row.repeats_within_10m,
                        row.harm,
                        row.last_real_find,
                        row.stop_right
                    )?;
                }
            }
        }
        Ok(())
    }

    fn write_test_runs(&self, f: &mut crate::git::TextBlock) -> fmt::Result {
        writeln!(f, "Test runs")?;
        match (
            &self.test_runs.runs,
            &self.test_runs.failures,
            &self.test_runs.duration_ms,
        ) {
            (KnownOrNot::Known(runs), KnownOrNot::Known(failures), duration_ms) => {
                let time = match duration_ms {
                    KnownOrNot::Known(ms) => format_duration_ms(*ms),
                    KnownOrNot::NotKnown => NOT_KNOWN.to_string(),
                };
                writeln!(
                    f,
                    "  Recorded runs in window: {runs} (failed {failures}, total target time {time})"
                )?;
            }
            _ => {
                writeln!(f, "  Recorded runs in window: {NOT_KNOWN}")?;
            }
        }
        if let KnownOrNot::Known(by_mode) = &self.test_runs.by_mode {
            if !by_mode.is_empty() {
                let modes: Vec<String> = by_mode
                    .iter()
                    .map(|m| {
                        let time = match m.duration_ms {
                            KnownOrNot::Known(ms) => format_duration_ms(ms),
                            KnownOrNot::NotKnown => format!("time {NOT_KNOWN}"),
                        };
                        format!("{} {} (failed {}, {time})", m.mode, m.runs, m.failures)
                    })
                    .collect();
                writeln!(f, "  By mode: {}", modes.join(", "))?;
            }
        }
        writeln!(
            f,
            "  Scope: local gate run records (target/codeflow-gate and CodeFlow home gate-runs); unrecorded runs are not known."
        )?;
        for note in &self.test_runs.notes {
            writeln!(f, "  Note: {note}.")?;
        }
        Ok(())
    }
}
