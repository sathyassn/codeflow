//! The refusal event (TSK-149, SPC-013 R-118 ledger row).
//!
//! When a git hook or a session guard stops an operation, it appends one
//! `refusal` event to `<state>/ledger/refusals/refusals.jsonl`, naming the
//! plane, the effective level and the blocking rules. The event carries no
//! command text, message, path or other operation content, so no secret a
//! command held can reach the ledger. A finding printed at `warn` stops
//! nothing and is never written.
//!
//! Each plane also writes one `refusal_recording_started` event the first
//! time it runs with this ledger type absent, so a reader can tell "no
//! refusal since recording began" from "never recorded". The ceremony
//! report reads both.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use serde::Deserialize;

use super::{files, Event, JsonlWriter, LedgerError, LedgerWriter};

/// Event type of one refused operation.
pub const REFUSAL: &str = "refusal";
/// Event type that marks when this clone began recording refusals.
pub const RECORDING_STARTED: &str = "refusal_recording_started";
/// The level a refused operation is written at.
pub const BLOCK: &str = "block";
/// How long a hook or guard waits for another writer's lock on this
/// ledger before it gives up on the record and keeps its verdict.
pub const LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(1);

/// Write the recording marker unless the refusals ledger already exists.
/// A second marker from a racing plane is harmless: readers take the
/// earliest.
///
/// # Errors
///
/// Returns the writer's error when the ledger cannot be written.
pub fn mark_recording(ledger_dir: &Path, timestamp: &str) -> Result<(), LedgerError> {
    let base = super::resolve_path_in(state_dir_of(ledger_dir), files::REFUSALS)?;
    if base.exists() {
        return Ok(());
    }
    append(ledger_dir, RECORDING_STARTED, timestamp, HashMap::new())
}

/// Append one refusal: the plane that stopped the operation and the rules
/// that blocked it, at [`BLOCK`]. Nothing else is written.
///
/// # Errors
///
/// Returns the writer's error when the ledger cannot be written.
pub fn record(
    ledger_dir: &Path,
    plane: &str,
    rules: &[&str],
    timestamp: &str,
) -> Result<(), LedgerError> {
    let mut data = HashMap::new();
    data.insert("plane".to_string(), serde_json::json!(plane));
    data.insert("level".to_string(), serde_json::json!(BLOCK));
    data.insert("rules".to_string(), serde_json::json!(rules));
    append(ledger_dir, REFUSAL, timestamp, data)
}

fn append(
    ledger_dir: &Path,
    event_type: &str,
    timestamp: &str,
    data: HashMap<String, serde_json::Value>,
) -> Result<(), LedgerError> {
    JsonlWriter::new(ledger_dir)?
        .with_lock_wait(LOCK_WAIT)
        .append_event(Event {
            event_type: event_type.to_string(),
            timestamp: timestamp.to_string(),
            session_id: None,
            worktree: None,
            data,
        })
}

/// `resolve_path_in` takes the state dir, the parent of `ledger/`.
fn state_dir_of(ledger_dir: &Path) -> &Path {
    ledger_dir.parent().unwrap_or(ledger_dir)
}

/// One recorded refusal, as read back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recorded {
    /// RFC 3339 UTC time of the refusal.
    pub timestamp: String,
    /// The plane that stopped the operation (`pre-push`, `git-guard`, ...).
    pub plane: String,
    /// Blocking rules named on the refusal event, deduplicated in order.
    pub rules: Vec<String>,
}

/// What the refusals ledger holds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Log {
    /// When recording began: the earliest marker, or the earliest refusal
    /// when a marker is missing; `None` when nothing was ever recorded.
    pub since: Option<String>,
    /// Every refusal at [`BLOCK`], oldest first. An event at any other
    /// level is not a refusal and is left out.
    pub refusals: Vec<Recorded>,
    /// Lines in the refusals ledger that could not be parsed as valid events.
    pub broken_lines: usize,
}

/// Minimal view of a refusal ledger line: discards any unexpected fields
/// (such as command text, paths or messages) during deserialization.
#[derive(Deserialize)]
struct RawEvent {
    #[serde(rename = "event")]
    event_type: String,
    timestamp: String,
    #[serde(default)]
    plane: Option<String>,
    #[serde(default)]
    level: Option<String>,
    #[serde(default)]
    rules: Option<Vec<String>>,
}

/// Parse an RFC 3339 timestamp into Unix epoch seconds (UTC).
///
/// Accepts `YYYY-MM-DDTHH:MM:SS` with optional fractional seconds and either
/// `Z` or a `±HH:MM` offset. Returns `None` for any invalid date or time.
#[must_use]
pub fn parse_rfc3339_secs(text: &str) -> Option<u64> {
    let bytes = text.as_bytes();
    if bytes.len() < 20
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !matches!(bytes[10], b'T' | b't')
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    let digits = |range: std::ops::Range<usize>| -> Option<u64> {
        let part = text.get(range)?;
        if part.bytes().all(|b| b.is_ascii_digit()) {
            part.parse::<u64>().ok()
        } else {
            None
        }
    };
    let year = digits(0..4)?;
    let month = digits(5..7)?;
    let day = digits(8..10)?;
    let hour = digits(11..13)?;
    let minute = digits(14..16)?;
    let second = digits(17..19)?;
    if !(1970..=9999).contains(&year)
        || !(1..=12).contains(&month)
        || day == 0
        || day > days_in_month(year, month)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let mut rest = &text[19..];
    if let Some(after_dot) = rest.strip_prefix('.') {
        let frac_len = after_dot
            .bytes()
            .take_while(u8::is_ascii_digit)
            .count();
        if frac_len == 0 {
            return None;
        }
        rest = &after_dot[frac_len..];
    }
    let offset_secs: i64 = match rest.as_bytes() {
        [b'Z' | b'z'] => 0,
        [sign @ (b'+' | b'-'), _, _, b':', _, _] => {
            let off_h = rest[1..3].parse::<i64>().ok()?;
            let off_m = rest[4..6].parse::<i64>().ok()?;
            if !rest[1..3].bytes().all(|b| b.is_ascii_digit())
                || !rest[4..6].bytes().all(|b| b.is_ascii_digit())
                || off_h > 23
                || off_m > 59
            {
                return None;
            }
            let total = off_h * 3600 + off_m * 60;
            if *sign == b'+' {
                total
            } else {
                -total
            }
        }
        _ => return None,
    };
    let days = days_from_civil(year, month, day);
    let local = i64::try_from(days * 86_400 + hour * 3600 + minute * 60 + second).ok()?;
    let utc = local.checked_sub(offset_secs)?;
    u64::try_from(utc).ok()
}

fn days_in_month(year: u64, month: u64) -> u64 {
    match month {
        2 if (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400) => {
            29
        }
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

fn days_from_civil(year: u64, month: u64, day: u64) -> u64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year / 400;
    let year_of_era = year - era * 400;
    let month_index = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * month_index + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// Whether `timestamp` lies within `[start, end]` (inclusive; `end == None`
/// is open-ended). Shared by both the ceremony report and `report checks`.
#[must_use]
pub fn in_window(timestamp: &str, start: &str, end: Option<&str>) -> bool {
    if let (Some(at), Some(lo)) = (parse_rfc3339_secs(timestamp), parse_rfc3339_secs(start)) {
        if at < lo {
            return false;
        }
        return match end {
            Some(hi_text) => parse_rfc3339_secs(hi_text)
                .map_or_else(|| timestamp <= hi_text, |hi| at <= hi),
            None => true,
        };
    }
    timestamp >= start && end.is_none_or(|hi| timestamp <= hi)
}

/// Read the refusals ledger under `ledger_dir`.
///
/// Reads both the base file (`refusals/refusals.jsonl`) and any session
/// fragments (`refusals/refusals-ses-*.jsonl`). Malformed lines are counted in
/// [`Log::broken_lines`] and skipped so a damaged line never hides valid
/// records or leaks line text.
///
/// # Errors
///
/// Returns the reader's error when the directory or a ledger file cannot be read.
pub fn read(ledger_dir: &Path) -> Result<Log, LedgerError> {
    let subdir = ledger_dir.join(files::REFUSALS);
    if crate::absence::proven_absent(&subdir)? {
        return Ok(Log::default());
    }

    let mut paths = Vec::new();
    let base_file = subdir.join(format!("{}.jsonl", files::REFUSALS));
    if !crate::absence::proven_absent(&base_file)? {
        paths.push(base_file);
    }

    let prefix = format!("{}-ses-", files::REFUSALS);
    let mut fragments = Vec::new();
    for entry in fs::read_dir(&subdir)? {
        let entry = entry?;
        let path = entry.path();
        if entry
            .file_name()
            .as_encoded_bytes()
            .starts_with(prefix.as_bytes())
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("jsonl"))
        {
            fragments.push(path);
        }
    }
    fragments.sort();
    paths.extend(fragments);

    let mut earliest: Option<(u64, String)> = None;
    let mut keyed: Vec<(u64, Recorded)> = Vec::new();
    let mut broken_lines = 0usize;

    for path in paths {
        let content = fs::read_to_string(&path)?;
        for line in content.split('\n') {
            if line.trim_matches([' ', '\t', '\r']).is_empty() {
                continue;
            }
            let Ok(raw) = serde_json::from_str::<RawEvent>(line) else {
                broken_lines += 1;
                continue;
            };
            let Some(secs) = parse_rfc3339_secs(&raw.timestamp) else {
                broken_lines += 1;
                continue;
            };
            let update_earliest = match &earliest {
                None => true,
                Some((best_secs, best_ts)) => {
                    secs < *best_secs || (secs == *best_secs && raw.timestamp < *best_ts)
                }
            };
            if update_earliest {
                earliest = Some((secs, raw.timestamp.clone()));
            }
            if raw.event_type == REFUSAL && raw.level.as_deref() == Some(BLOCK) {
                let mut rules = Vec::new();
                if let Some(raw_rules) = raw.rules {
                    for rule in raw_rules {
                        if !rule.is_empty() && !rules.contains(&rule) {
                            rules.push(rule);
                        }
                    }
                }
                keyed.push((
                    secs,
                    Recorded {
                        timestamp: raw.timestamp,
                        plane: raw.plane.unwrap_or_default(),
                        rules,
                    },
                ));
            }
        }
    }

    keyed.sort_by(|(a_secs, a), (b_secs, b)| {
        a_secs
            .cmp(b_secs)
            .then_with(|| a.timestamp.cmp(&b.timestamp))
    });

    Ok(Log {
        since: earliest.map(|(_, ts)| ts),
        refusals: keyed.into_iter().map(|(_, rec)| rec).collect(),
        broken_lines,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ledger() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let ledger = dir.path().join("codeflow").join("ledger");
        (dir, ledger)
    }

    #[test]
    fn a_refusal_names_the_plane_level_and_rules_and_nothing_else() {
        let (_dir, ledger) = ledger();
        record(
            &ledger,
            "pre-push",
            &["git.push_to_protected"],
            "2026-09-28T10:00:00Z",
        )
        .unwrap();
        let line = std::fs::read_to_string(ledger.join("refusals").join("refusals.jsonl")).unwrap();
        let value: serde_json::Value = serde_json::from_str(line.trim()).unwrap();
        let mut keys: Vec<_> = value.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(keys, ["event", "level", "plane", "rules", "timestamp"]);
        assert_eq!(value["event"], "refusal");
        assert_eq!(value["level"], "block");
        assert_eq!(value["rules"], serde_json::json!(["git.push_to_protected"]));
    }

    #[test]
    fn the_marker_is_written_once_and_dates_the_log() {
        let (_dir, ledger) = ledger();
        assert_eq!(read(&ledger).unwrap(), Log::default());
        mark_recording(&ledger, "2026-09-28T09:00:00Z").unwrap();
        mark_recording(&ledger, "2026-09-28T09:30:00Z").unwrap();
        record(
            &ledger,
            "git-guard",
            &["git.commit_to_protected"],
            "2026-09-28T10:00:00Z",
        )
        .unwrap();
        let log = read(&ledger).unwrap();
        assert_eq!(log.since.as_deref(), Some("2026-09-28T09:00:00Z"));
        assert_eq!(
            log.refusals,
            [Recorded {
                timestamp: "2026-09-28T10:00:00Z".to_string(),
                plane: "git-guard".to_string(),
                rules: vec!["git.commit_to_protected".to_string()],
            }]
        );
        let text = std::fs::read_to_string(ledger.join("refusals").join("refusals.jsonl")).unwrap();
        assert_eq!(text.matches(RECORDING_STARTED).count(), 1, "{text}");
    }

    #[test]
    fn a_held_lock_bounds_the_marker_and_the_refusal() {
        use fs2::FileExt;
        let (_dir, ledger) = ledger();
        let lock_path = ledger.join("refusals").join("refusals.jsonl.lock");
        std::fs::create_dir_all(lock_path.parent().unwrap()).unwrap();
        let holder = std::fs::File::create(&lock_path).unwrap();
        holder.lock_exclusive().unwrap();
        for attempt in [
            mark_recording(&ledger, "2026-09-28T09:00:00Z"),
            record(
                &ledger,
                "pre-push",
                &["git.push_to_protected"],
                "2026-09-28T10:00:00Z",
            ),
        ] {
            match attempt {
                Err(LedgerError::LockTimeout { path, waited }) => {
                    assert_eq!(path, lock_path);
                    assert_eq!(waited, LOCK_WAIT);
                }
                other => panic!("expected a lock timeout, got {other:?}"),
            }
        }
        holder.unlock().unwrap();
        record(
            &ledger,
            "pre-push",
            &["git.push_to_protected"],
            "2026-09-28T10:00:00Z",
        )
        .unwrap();
        assert_eq!(read(&ledger).unwrap().refusals.len(), 1);
    }

    #[test]
    fn an_event_at_warn_is_not_a_refusal() {
        let (_dir, ledger) = ledger();
        let mut data = HashMap::new();
        data.insert("plane".to_string(), serde_json::json!("pre-push"));
        data.insert("level".to_string(), serde_json::json!("warn"));
        append(&ledger, REFUSAL, "2026-09-28T10:00:00Z", data).unwrap();
        let log = read(&ledger).unwrap();
        assert!(log.refusals.is_empty(), "{log:?}");
        assert_eq!(log.since.as_deref(), Some("2026-09-28T10:00:00Z"));
    }
}
