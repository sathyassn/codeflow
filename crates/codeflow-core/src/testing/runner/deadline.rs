//! Target deadline decisions. Only parent-observed output and scoped CPU are activity.
use std::time::Duration;

use serde::{Deserialize, Serialize};

// About four times the supplied quiet coverage run (1713s). TSK-1279 removes
// the self-contention behind the observed fivefold slowdown. Tune with evidence.
pub const HEAVY_TIMEOUT_MULTIPLIER: u64 = 4;
/// Default per-target `cleanup_grace_seconds`: the bound on termination,
/// reaping, watcher shutdown and pipe draining after termination starts.
pub const DEFAULT_CLEANUP_GRACE_SECONDS: u64 = 5;
/// Largest `cleanup_grace_seconds`. Cleanup is bounded work, and an hour
/// keeps every deadline sum far inside `Instant` and `Duration` arithmetic.
pub const MAX_CLEANUP_GRACE_SECONDS: u64 = 3600;
/// Default per-target `cleanup_records_seconds`: the bound on the update of
/// the run's lock records after a target ended, counted from its own start.
/// It shares `MAX_CLEANUP_GRACE_SECONDS` as its largest value.
pub const DEFAULT_CLEANUP_RECORDS_SECONDS: u64 = 60;
pub const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(300);
pub const DEFAULT_STALL_SECONDS: u64 = 300;
pub const MAX_TIMEOUT_SECONDS: u64 =
    (u64::MAX - DEFAULT_CLEANUP_GRACE_SECONDS * 1_000) / (HEAVY_TIMEOUT_MULTIPLIER * 1_000);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetStatus {
    Passed,
    Failed,
    Stalled,
    TimedOut,
    CleanupIncomplete,
    /// The runner could not read the target's own end status, so a pass
    /// is not confirmed. Never green.
    NotConfirmed,
    NotRun,
}

impl TargetStatus {
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Failed => "FAILED",
            Self::Stalled => "stalled",
            Self::TimedOut => "timed out",
            Self::CleanupIncomplete => "cleanup incomplete",
            Self::NotConfirmed => "not confirmed: the end status of the target is not known",
            Self::NotRun => "not run",
        }
    }

    #[must_use]
    pub fn prerequisite(self) -> &'static str {
        match self {
            Self::Stalled => "not run: prerequisite stalled",
            Self::TimedOut => "not run: prerequisite timed out",
            Self::CleanupIncomplete => "not run: prerequisite cleanup incomplete",
            Self::NotConfirmed => "not run: prerequisite not confirmed",
            _ => "not run: prerequisite failed",
        }
    }

    /// The cf-ui sign for this target outcome.
    #[must_use]
    pub fn sign(self) -> crate::terminal::Sign {
        match self {
            Self::Passed => crate::terminal::Sign::Approved,
            Self::Failed => crate::terminal::Sign::Failed,
            Self::Stalled | Self::TimedOut => crate::terminal::Sign::Overdue,
            Self::CleanupIncomplete => crate::terminal::Sign::NeedsYou,
            Self::NotConfirmed => crate::terminal::Sign::Unknown,
            Self::NotRun => crate::terminal::Sign::Inactive,
        }
    }

    /// The cf-ui terminal token (sign beside word) for this target outcome.
    #[must_use]
    pub fn token(self, style: crate::terminal::Style) -> crate::terminal::Token {
        match self {
            Self::Passed => self.sign().with_word("Passed", style),
            Self::Failed => self.sign().token(style),
            Self::Stalled => self.sign().with_word("Stalled", style),
            Self::TimedOut => self.sign().with_word("Timed out", style),
            Self::CleanupIncomplete => self.sign().with_word("Cleanup incomplete", style),
            Self::NotConfirmed => self.sign().with_word("Not confirmed", style),
            Self::NotRun => self.sign().with_word("Not run", style),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct WorkerGrant {
    pub granted: usize,
    pub full: usize,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CpuState {
    Unknown,
    Active,
    Idle,
    Unavailable,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Supervision {
    pub status: TargetStatus,
    pub heavy: bool,
    pub base_seconds: u64,
    pub ceiling_seconds: u64,
    pub stall_seconds: u64,
    pub workers: Option<WorkerGrant>,
    pub cpu_usec: Option<u64>,
    pub cpu_state: CpuState,
    pub cpu_source: Option<String>,
    pub early_stall_unavailable: Option<String>,
    pub target_pid: u32,
    pub cgroup: Option<String>,
    pub cgroup_identity: Option<(u64, u64)>,
    pub cleanup_details: Vec<String>,
    /// Set when the test passed with its end status known and 0, its
    /// processes ended, and only the record update did not finish in its
    /// limit (`cleanup_incomplete: warn`). Each entry names what was left.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cleanup_not_complete: Vec<String>,
}

impl Supervision {
    #[must_use]
    pub fn detail(&self) -> String {
        match self.status {
            TargetStatus::Stalled => {
                let workers = self.workers.map_or_else(
                    || "workers unknown".into(),
                    |w| format!("workers {} of {}", w.granted, w.full),
                );
                format!(
                    "stalled: no progress for {} s ({workers})",
                    self.stall_seconds
                )
            }
            TargetStatus::TimedOut if self.heavy => {
                format!("timed out at the ceiling after {} s", self.ceiling_seconds)
            }
            TargetStatus::TimedOut => format!(
                "TIMEOUT: exceeded timeout_seconds limit; timeout after {}s",
                self.ceiling_seconds
            ),
            other => other.label().into(),
        }
    }
}

#[must_use]
pub fn result_status(exit: i32, error: Option<&str>, info: Option<&Supervision>) -> TargetStatus {
    if let Some(info) = info {
        if info.status != TargetStatus::Passed && info.status != TargetStatus::Failed {
            return info.status;
        }
    }
    if exit == 0 && error.is_none() {
        TargetStatus::Passed
    } else {
        TargetStatus::Failed
    }
}

/// The warning for a target whose limit is below twice the time it took, with
/// the `timeout_seconds` that clears it. `None` when the limit is long enough
/// or the target did not end by itself: a stopped target has no measured time.
#[must_use]
pub fn short_limit(
    name: &str,
    status: TargetStatus,
    duration_ms: u64,
    info: &Supervision,
) -> Option<String> {
    if !matches!(status, TargetStatus::Passed | TargetStatus::Failed) {
        return None;
    }
    let twice_ms = duration_ms.saturating_mul(2);
    if twice_ms <= info.ceiling_seconds.saturating_mul(1000) {
        return None;
    }
    let (times, basis) = if info.heavy {
        (
            HEAVY_TIMEOUT_MULTIPLIER,
            format!(", {HEAVY_TIMEOUT_MULTIPLIER} times its timeout_seconds"),
        )
    } else {
        (1, String::new())
    };
    let base = twice_ms.div_ceil(times * 1000);
    let advice = if base > MAX_TIMEOUT_SECONDS {
        "and no allowed timeout_seconds is high enough; split the target".to_string()
    } else {
        format!("so set timeout_seconds to {base} or more")
    };
    Some(format!(
        "warning: target '{name}' ran for {}.{} s and its limit is {} s{basis}; a limit is at \
         least twice the longest measured time, {advice}",
        duration_ms / 1000,
        duration_ms % 1000 / 100,
        info.ceiling_seconds,
    ))
}

/// Elapsed durations make the boundary testable without long sleeps or distant Instants.
pub(super) struct Deadline {
    pub info: Supervision,
    pub ceiling: Duration,
    /// The target's `cleanup_grace_seconds`, default five seconds.
    pub cleanup_grace: Duration,
    /// The target's `cleanup_records_seconds`: the record update after the
    /// target ended has this long, counted from the update's own start.
    /// Only Unix makes that update.
    #[cfg_attr(not(unix), allow(dead_code))]
    pub cleanup_records: Duration,
    /// The target's `cleanup_incomplete` is `block`: a slow record update
    /// fails a target whose test passed.
    pub cleanup_block: bool,
    last_activity: Duration,
    next_heartbeat: Duration,
}

impl Deadline {
    pub fn new(base: Duration, heavy: bool, stall: u64, workers: Option<WorkerGrant>) -> Self {
        Self {
            ceiling: base.saturating_mul(if heavy {
                u32::try_from(HEAVY_TIMEOUT_MULTIPLIER).expect("small multiplier")
            } else {
                1
            }),
            info: Supervision {
                status: TargetStatus::Passed,
                heavy,
                base_seconds: base.as_secs(),
                ceiling_seconds: base.as_secs() * if heavy { HEAVY_TIMEOUT_MULTIPLIER } else { 1 },
                stall_seconds: stall,
                workers,
                cpu_usec: None,
                cpu_state: CpuState::Unknown,
                cpu_source: None,
                early_stall_unavailable: None,
                target_pid: 0,
                cgroup: None,
                cgroup_identity: None,
                cleanup_details: Vec::new(),
                cleanup_not_complete: Vec::new(),
            },
            cleanup_grace: Duration::from_secs(DEFAULT_CLEANUP_GRACE_SECONDS),
            cleanup_records: Duration::from_secs(DEFAULT_CLEANUP_RECORDS_SECONDS),
            cleanup_block: false,
            last_activity: Duration::ZERO,
            next_heartbeat: HEARTBEAT_INTERVAL,
        }
    }

    pub fn output(&mut self, now: Duration) {
        self.last_activity = now;
    }

    pub fn cpu(&mut self, now: Duration, sample: Result<u64, String>) {
        match sample {
            Ok(value) => {
                self.info.cpu_state = if value > self.info.cpu_usec.unwrap_or(0) {
                    CpuState::Active
                } else {
                    CpuState::Idle
                };
                if self.info.cpu_usec.is_some_and(|old| value < old) {
                    self.unavailable("CPU counter regressed".into());
                    return;
                } else if value > self.info.cpu_usec.unwrap_or(0) {
                    self.last_activity = now;
                }
                self.info.cpu_usec = Some(value);
            }
            Err(reason) => self.unavailable(reason),
        }
    }

    pub fn unavailable(&mut self, reason: String) {
        self.info.cpu_state = CpuState::Unavailable;
        if self.info.early_stall_unavailable.is_none() {
            self.info.early_stall_unavailable = Some(reason);
        }
    }

    pub fn decision(&self, now: Duration) -> Option<TargetStatus> {
        if now >= self.ceiling {
            Some(TargetStatus::TimedOut)
        } else if self.info.heavy
            && self.info.early_stall_unavailable.is_none()
            && now.saturating_sub(self.last_activity)
                >= Duration::from_secs(self.info.stall_seconds)
        {
            Some(TargetStatus::Stalled)
        } else {
            None
        }
    }

    pub fn heartbeat(&mut self, now: Duration, tests: &str) -> Option<String> {
        if !self.info.heavy || now < self.next_heartbeat {
            return None;
        }
        self.next_heartbeat = now.saturating_add(HEARTBEAT_INTERVAL);
        let observed = self
            .info
            .cpu_usec
            .map_or_else(|| "unknown".into(), |value| format!("{value} us"));
        let cpu = self.info.early_stall_unavailable.as_ref().map_or_else(
            || format!("{observed} (scoped accounting)"),
            |why| format!("early stall unavailable: {why}; observed {observed}"),
        );
        Some(format!(
            "tests done: {tests}; CPU state: {:?}; CPU: {cpu}; elapsed {} s",
            self.info.cpu_state,
            now.as_secs()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deadline_invariants_hold_across_windows_and_activity_times() {
        for base in 1..=32 {
            for stall in [1, base, 4 * base, 4 * base + 1] {
                for activity in [0, base, 4 * base - 1, 4 * base] {
                    let mut d = Deadline::new(Duration::from_secs(base), true, stall, None);
                    d.output(Duration::from_secs(activity));
                    assert_eq!(
                        d.decision(Duration::from_secs(4 * base)),
                        Some(TargetStatus::TimedOut)
                    );
                    d.unavailable("incomplete accounting".into());
                    for elapsed in [0, base, 4 * base - 1] {
                        assert_eq!(d.decision(Duration::from_secs(elapsed)), None);
                    }
                }
            }
        }
    }

    /// Exactly half the limit is enough, one millisecond more is named, and
    /// the value the warning gives clears it, for light and heavy targets.
    #[test]
    fn a_limit_below_twice_the_measured_time_names_the_value_that_clears_it() {
        let limit = |base, heavy| Deadline::new(Duration::from_secs(base), heavy, 300, None).info;
        let passed = TargetStatus::Passed;
        assert_eq!(short_limit("t", passed, 50_000, &limit(100, false)), None);
        assert_eq!(
            short_limit("t", passed, 62_340, &limit(100, false)).unwrap(),
            "warning: target 't' ran for 62.3 s and its limit is 100 s; a limit is at least \
             twice the longest measured time, so set timeout_seconds to 125 or more"
        );
        for (base, heavy, duration, wanted) in [
            (100, false, 50_001, 101),
            (100, false, 99_999, 200),
            (100, true, 200_001, 101),
            (100, true, 399_000, 200),
            (1, false, 501, 2),
        ] {
            let text = short_limit("t", passed, duration, &limit(base, heavy)).unwrap();
            assert!(text.contains(&format!("to {wanted} or more")), "{text}");
            assert_eq!(
                text.contains("4 times its timeout_seconds"),
                heavy,
                "{text}"
            );
            assert_eq!(
                short_limit("t", passed, duration, &limit(wanted, heavy)),
                None
            );
        }
        assert_eq!(short_limit("t", passed, 200_000, &limit(100, true)), None);
    }

    /// A target that was stopped or never ran has no measured time to judge,
    /// one that failed by itself has, and an extreme time does not overflow.
    #[test]
    fn only_a_target_that_ended_by_itself_is_judged_against_its_limit() {
        let info = Deadline::new(Duration::from_secs(10), false, 300, None).info;
        for status in [
            TargetStatus::Stalled,
            TargetStatus::TimedOut,
            TargetStatus::CleanupIncomplete,
            TargetStatus::NotRun,
        ] {
            assert_eq!(short_limit("t", status, 10_000, &info), None, "{status:?}");
        }
        assert!(short_limit("t", TargetStatus::Failed, 9_000, &info).is_some());
        // No allowed value is high enough for this time, so none is named.
        for heavy in [false, true] {
            let info = Deadline::new(Duration::from_secs(10), heavy, 300, None).info;
            let text = short_limit("t", TargetStatus::Passed, u64::MAX, &info).unwrap();
            assert!(text.ends_with("no allowed timeout_seconds is high enough; split the target"));
            assert!(!text.contains("or more"), "{text}");
        }
        let longest = Deadline::new(Duration::from_secs(MAX_TIMEOUT_SECONDS), true, 300, None).info;
        assert_eq!(short_limit("t", TargetStatus::Passed, 1, &longest), None);
    }

    #[test]
    fn stall_detail_and_serialized_status_are_distinct_from_failure() {
        let mut d = Deadline::new(
            Duration::from_secs(10),
            true,
            3,
            Some(WorkerGrant {
                granted: 1,
                full: 9,
            }),
        );
        d.info.status = TargetStatus::Stalled;
        assert_eq!(
            d.info.detail(),
            "stalled: no progress for 3 s (workers 1 of 9)"
        );
        assert_eq!(
            TargetStatus::Stalled.prerequisite(),
            "not run: prerequisite stalled"
        );
        assert_eq!(TargetStatus::Failed.label(), "FAILED");
        let status = serde_json::to_value(d.info.status).unwrap();
        assert_eq!(status, "stalled");
    }

    #[test]
    fn activity_stall_ceiling_and_unavailability_have_distinct_boundaries() {
        let mut d = Deadline::new(Duration::from_secs(100), true, 5, None);
        d.cpu(Duration::from_secs(4), Ok(10));
        assert_eq!(d.decision(Duration::from_secs(8)), None);
        assert_eq!(
            d.decision(Duration::from_secs(9)),
            Some(TargetStatus::Stalled)
        );
        d.unavailable("lost accounting".into());
        assert_eq!(d.decision(Duration::from_secs(399)), None);
        d.output(Duration::from_secs(400));
        assert_eq!(
            d.decision(Duration::from_secs(400)),
            Some(TargetStatus::TimedOut)
        );
    }

    #[test]
    fn heartbeats_do_not_refresh_activity_and_show_unknown_counts() {
        let mut d = Deadline::new(Duration::from_secs(1000), true, 301, None);
        assert!(d.heartbeat(Duration::from_secs(299), "unknown").is_none());
        assert!(d
            .heartbeat(Duration::from_secs(300), "unknown")
            .unwrap()
            .contains("tests done: unknown"));
        assert_eq!(
            d.decision(Duration::from_secs(301)),
            Some(TargetStatus::Stalled)
        );
        assert!(d
            .heartbeat(Duration::from_secs(600), "12 of 20")
            .unwrap()
            .contains("12 of 20"));
        d.unavailable("no delegated cgroup".into());
        let line = d.heartbeat(Duration::from_secs(900), "unknown").unwrap();
        assert!(line.contains("no delegated cgroup"));
        assert!(line.contains("observed unknown"));
        assert!(!line.contains("None"));
        assert_eq!(
            d.decision(Duration::from_secs(4000)),
            Some(TargetStatus::TimedOut)
        );
    }

    /// TSK-1318 AC-8: the supervisor's rule on both sides of a one-second
    /// window, with samples injected once a second as the runner takes them.
    /// CPU that rises at every sample keeps a silent target alive past many
    /// windows. A live target whose CPU then stays flat for a full window is
    /// stalled, whatever it used before; the replayed numbers are those of
    /// the hosted Windows failure (job 127544514574).
    #[test]
    fn rising_cpu_outlasts_the_window_and_a_flat_window_stalls() {
        let mut d = Deadline::new(Duration::from_secs(2), true, 1, None);
        let samples = [0, 400_000, 1_000_000, 1_700_000, 2_312_500];
        for (second, cpu) in (0_u64..).zip(samples) {
            let now = Duration::from_secs(second);
            d.cpu(now, Ok(cpu));
            if second > 0 {
                assert!(matches!(d.info.cpu_state, CpuState::Active));
            }
            assert_eq!(d.decision(now + Duration::from_millis(999)), None);
        }
        d.cpu(Duration::from_secs(5), Ok(2_312_500));
        assert!(matches!(d.info.cpu_state, CpuState::Idle));
        assert_eq!(
            d.decision(Duration::from_secs(5)),
            Some(TargetStatus::Stalled)
        );
        assert_eq!(d.info.cpu_usec, Some(2_312_500));
    }

    #[test]
    fn unknown_or_regressing_cpu_never_authorizes_a_stall() {
        for sample in [Err("unreadable".into()), Ok(1)] {
            let mut d = Deadline::new(Duration::from_secs(10), true, 1, None);
            d.cpu(Duration::ZERO, Ok(100));
            d.cpu(Duration::ZERO, sample);
            assert_eq!(d.decision(Duration::from_secs(39)), None);
            assert_eq!(
                d.decision(Duration::from_secs(40)),
                Some(TargetStatus::TimedOut)
            );
        }
    }
}
