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
//! report and `codeflow report checks` read both. `report checks` takes
//! only that marker as the start of recording: for it, a ledger without
//! one has no known start.

use std::collections::HashMap;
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
/// The most bytes [`read`] takes from one refusals ledger file, the base
/// file or one session fragment. A larger file makes the ledger unreadable
/// rather than read in part.
pub const FILE_LIMIT: u64 = 64 * 1024 * 1024;
/// The most names [`read`] lists in the refusals folder.
pub const FOLDER_LIMIT: usize = 100_000;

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
    /// The event names no rule, or its `rules` field holds something other
    /// than non-empty rule names: missing, `null`, not a list, empty, or an
    /// entry that is not a non-empty string. The stop still counts.
    pub rule_not_named: bool,
}

/// What the refusals ledger holds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Log {
    /// The earliest valid event of any kind, as `report ceremony` has read
    /// it since TSK-149: the marker, or the earliest event when a marker is
    /// missing; `None` when nothing was ever recorded. It is no proof that
    /// recording covered a window; see [`Self::recording_started`].
    pub since: Option<String>,
    /// When recording began: the earliest [`RECORDING_STARTED`] marker
    /// alone. `None` when the ledger holds no valid marker, even when it
    /// holds refusals: then the start of recording is not known
    /// (TSK-1845; `report checks` reads only this field for coverage).
    pub recording_started: Option<String>,
    /// Every refusal at [`BLOCK`], oldest first. An event at any other
    /// level is not a refusal and is left out.
    pub refusals: Vec<Recorded>,
    /// Lines in the refusals ledger that could not be read as valid events,
    /// a line that is not valid UTF-8 included.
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
    /// Read as any JSON value, so a block event whose rules are damaged
    /// still counts as a stop under "rule not named" (see [`named_rules`]).
    #[serde(default)]
    rules: Option<serde_json::Value>,
}

/// The non-empty rule names of a `rules` field, deduplicated in order, and
/// whether a rule is not named: the field is missing, not a list, empty, or
/// holds an entry that is not a non-empty string.
fn named_rules(raw: Option<serde_json::Value>) -> (Vec<String>, bool) {
    let Some(serde_json::Value::Array(items)) = raw else {
        return (Vec::new(), true);
    };
    let mut rules = Vec::new();
    let mut not_named = items.is_empty();
    for item in items {
        match item {
            serde_json::Value::String(rule) if !rule.is_empty() => {
                if !rules.contains(&rule) {
                    rules.push(rule);
                }
            }
            _ => not_named = true,
        }
    }
    (rules, not_named)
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
        let frac_len = after_dot.bytes().take_while(u8::is_ascii_digit).count();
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
            Some(hi_text) => {
                parse_rfc3339_secs(hi_text).map_or_else(|| timestamp <= hi_text, |hi| at <= hi)
            }
            None => true,
        };
    }
    timestamp >= start && end.is_none_or(|hi| timestamp <= hi)
}

/// Keep in `slot` the earlier of it and (`secs`, `timestamp`); equal
/// seconds keep the smaller text.
fn keep_earliest(slot: &mut Option<(u64, String)>, secs: u64, timestamp: &str) {
    let earlier = match slot {
        None => true,
        Some((best_secs, best_ts)) => {
            secs < *best_secs || (secs == *best_secs && timestamp < best_ts.as_str())
        }
    };
    if earlier {
        *slot = Some((secs, timestamp.to_string()));
    }
}

/// The message for a refusal file whose name is not UTF-8. Each invalid byte
/// is shown escaped (`\xff`), so the reader can find the file.
fn name_not_utf8(name: &std::ffi::OsStr) -> String {
    format!(
        "{}/{} has a name that is not UTF-8, so its refusals cannot be read",
        files::REFUSALS,
        crate::git::GitName::from_os_str(name).display()
    )
}

/// Read the refusals ledger under `ledger_dir`.
///
/// Reads both the base file (`refusals/refusals.jsonl`) and any session
/// fragments (`refusals/refusals-ses-*.jsonl`) through `crate::contained`:
/// no link is followed, only a regular file is read, a pipe or device is
/// refused without waiting on it, and a file over [`FILE_LIMIT`] bytes is
/// refused. A line that is not valid UTF-8 or not a valid event is counted
/// in [`Log::broken_lines`] and skipped, so a damaged line never hides the
/// other records or leaks its text.
///
/// # Errors
///
/// Returns the reader's error when the folder or a ledger file cannot be
/// read: a link, a special file, a file over [`FILE_LIMIT`] bytes, or more
/// than [`FOLDER_LIMIT`] names in the folder.
pub fn read(ledger_dir: &Path) -> Result<Log, LedgerError> {
    let subdir = ledger_dir.join(files::REFUSALS);
    if crate::absence::proven_absent(&subdir)? {
        return Ok(Log::default());
    }
    let tree = crate::contained::Tree::open(ledger_dir)?;

    let base_name = format!("{}.jsonl", files::REFUSALS);
    let prefix = format!("{}-ses-", files::REFUSALS);
    let mut base = Vec::new();
    let mut fragments = Vec::new();
    for name in tree.entries(files::REFUSALS, FOLDER_LIMIT)? {
        let Some(name) = name.to_str() else {
            // CodeFlow names its refusal files in ASCII. One whose name is
            // not UTF-8 but starts like them cannot be read by that name,
            // so the log is not complete: say so, never count it as none.
            if name
                .as_encoded_bytes()
                .starts_with(files::REFUSALS.as_bytes())
            {
                return Err(LedgerError::Corrupt(name_not_utf8(&name)));
            }
            continue;
        };
        if name == base_name {
            base.push(name.to_string());
        } else if name.starts_with(&prefix)
            && Path::new(name)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("jsonl"))
        {
            fragments.push(name.to_string());
        }
    }
    fragments.sort();

    let mut earliest: Option<(u64, String)> = None;
    let mut marker: Option<(u64, String)> = None;
    let mut keyed: Vec<(u64, Recorded)> = Vec::new();
    let mut broken_lines = 0usize;

    for name in base.into_iter().chain(fragments) {
        let content = tree.read(&format!("{}/{name}", files::REFUSALS), FILE_LIMIT)?;
        for line in content.split(|byte| *byte == b'\n') {
            let Ok(line) = std::str::from_utf8(line) else {
                broken_lines += 1;
                continue;
            };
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
            keep_earliest(&mut earliest, secs, &raw.timestamp);
            if raw.event_type == RECORDING_STARTED {
                keep_earliest(&mut marker, secs, &raw.timestamp);
            }
            if raw.event_type == REFUSAL && raw.level.as_deref() == Some(BLOCK) {
                let (rules, rule_not_named) = named_rules(raw.rules);
                keyed.push((
                    secs,
                    Recorded {
                        timestamp: raw.timestamp,
                        plane: raw.plane.unwrap_or_default(),
                        rules,
                        rule_not_named,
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
        recording_started: marker.map(|(_, ts)| ts),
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
            log.recording_started.as_deref(),
            Some("2026-09-28T09:00:00Z")
        );
        assert_eq!(
            log.refusals,
            [Recorded {
                timestamp: "2026-09-28T10:00:00Z".to_string(),
                plane: "git-guard".to_string(),
                rules: vec!["git.commit_to_protected".to_string()],
                rule_not_named: false,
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

    fn write_lines(ledger: &Path, name: &str, bytes: &[u8]) {
        let dir = ledger.join("refusals");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(name), bytes).unwrap();
    }

    /// TSK-1845 fault 2: no valid event other than the marker sets
    /// `recording_started`; `since` keeps the earliest valid event, as the
    /// ceremony report reads it; a refusal before the marker is still read.
    #[test]
    fn only_the_marker_dates_the_log() {
        let (_dir, ledger) = ledger();
        write_lines(
            &ledger,
            "refusals.jsonl",
            br#"{"event":"refusal","timestamp":"2026-09-01T00:00:00Z","plane":"pre-push","level":"block","rules":["a"]}
{"event":"other","timestamp":"2026-08-01T00:00:00Z"}
{"event":"refusal","timestamp":"2026-07-01T00:00:00Z","plane":"pre-push","level":"warn","rules":["a"]}
"#,
        );
        let log = read(&ledger).unwrap();
        assert_eq!(log.recording_started, None, "{log:?}");
        assert_eq!(log.since.as_deref(), Some("2026-07-01T00:00:00Z"));
        assert_eq!(log.refusals.len(), 1, "{log:?}");
        write_lines(
            &ledger,
            "refusals-ses-1.jsonl",
            br#"{"event":"refusal_recording_started","timestamp":"2026-09-02T00:00:00Z"}
"#,
        );
        let log = read(&ledger).unwrap();
        assert_eq!(
            log.recording_started.as_deref(),
            Some("2026-09-02T00:00:00Z")
        );
        assert_eq!(log.since.as_deref(), Some("2026-07-01T00:00:00Z"));
        assert_eq!(log.refusals.len(), 1, "{log:?}");
    }

    /// TSK-1845 fault 2: a valid block event whose rules are damaged is a
    /// stop with its rule not named, never a broken line.
    #[test]
    fn a_block_with_damaged_rules_counts_with_its_rule_not_named() {
        let (_dir, ledger) = ledger();
        let lines = [
            r#"{"event":"refusal","timestamp":"2026-09-01T00:00:01Z","plane":"p","level":"block","rules":"git.x"}"#,
            r#"{"event":"refusal","timestamp":"2026-09-01T00:00:02Z","plane":"p","level":"block","rules":[1]}"#,
            r#"{"event":"refusal","timestamp":"2026-09-01T00:00:03Z","plane":"p","level":"block","rules":[]}"#,
            r#"{"event":"refusal","timestamp":"2026-09-01T00:00:04Z","plane":"p","level":"block","rules":null}"#,
            r#"{"event":"refusal","timestamp":"2026-09-01T00:00:05Z","plane":"p","level":"block"}"#,
            r#"{"event":"refusal","timestamp":"2026-09-01T00:00:06Z","plane":"p","level":"block","rules":["git.a",2,""]}"#,
            r#"{"event":"refusal","timestamp":"2026-09-01T00:00:07Z","plane":"p","level":"block","rules":["git.a","git.a"]}"#,
        ];
        write_lines(
            &ledger,
            "refusals.jsonl",
            (lines.join("\n") + "\n").as_bytes(),
        );
        let log = read(&ledger).unwrap();
        assert_eq!(log.broken_lines, 0, "{log:?}");
        let seen: Vec<(Vec<String>, bool)> = log
            .refusals
            .iter()
            .map(|r| (r.rules.clone(), r.rule_not_named))
            .collect();
        let a = || vec!["git.a".to_string()];
        assert_eq!(
            seen,
            [
                (vec![], true),
                (vec![], true),
                (vec![], true),
                (vec![], true),
                (vec![], true),
                (a(), true),
                (a(), false),
            ]
        );
    }

    /// TSK-1845 fault 6: a line that is not valid UTF-8 is one broken line;
    /// the lines around it are read.
    #[cfg(unix)]
    #[test]
    fn a_refusal_file_whose_name_is_not_utf8_makes_the_log_unreadable() {
        use std::os::unix::ffi::OsStrExt;
        let dir = tempfile::tempdir().unwrap();
        let ledger = dir.path().join("ledger");
        write_lines(&ledger, "refusals.jsonl", b"");
        let odd = ledger
            .join("refusals")
            .join(std::ffi::OsStr::from_bytes(b"refusals-ses-\xff.jsonl"));
        // Some file systems and sandbox profiles cannot create the name.
        if std::fs::write(&odd, b"").is_err() {
            return;
        }
        // Before, the file was passed over and its refusals read as none.
        let Err(LedgerError::Corrupt(message)) = read(&ledger) else {
            panic!("a refusal file that cannot be read by name must stop the read");
        };
        assert!(message.contains("refusals-ses-\\xff.jsonl"), "{message}");
    }

    /// The message alone, so it is tested where no such file can be created.
    #[cfg(unix)]
    #[test]
    fn the_message_shows_the_bytes_of_a_name_that_is_not_utf8() {
        use std::os::unix::ffi::OsStrExt;
        assert_eq!(
            name_not_utf8(std::ffi::OsStr::from_bytes(b"refusals-ses-\xff.jsonl")),
            "refusals/refusals-ses-\\xff.jsonl has a name that is not UTF-8, so its refusals cannot be read"
        );
    }

    #[test]
    fn a_line_of_broken_utf8_is_counted_and_the_rest_is_read() {
        let (_dir, ledger) = ledger();
        let mut bytes =
            br#"{"event":"refusal_recording_started","timestamp":"2026-09-01T00:00:00Z"}"#.to_vec();
        bytes.extend_from_slice(b"\n{\"event\":\"refusal\",\"bad\":\"\xff\xfe\"}\n");
        bytes.extend_from_slice(
            br#"{"event":"refusal","timestamp":"2026-09-01T01:00:00Z","plane":"pre-push","level":"block","rules":["a"]}"#,
        );
        bytes.push(b'\n');
        write_lines(&ledger, "refusals.jsonl", &bytes);
        let log = read(&ledger).unwrap();
        assert_eq!(log.broken_lines, 1, "{log:?}");
        assert_eq!(log.since.as_deref(), Some("2026-09-01T00:00:00Z"));
        assert_eq!(log.refusals.len(), 1, "{log:?}");
    }

    /// TSK-1845 fault 6: a file over the stated limit is refused without
    /// being read.
    #[test]
    fn a_file_over_the_limit_is_refused() {
        let (_dir, ledger) = ledger();
        write_lines(&ledger, "refusals.jsonl", b"");
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(ledger.join("refusals").join("refusals.jsonl"))
            .unwrap();
        file.set_len(FILE_LIMIT + 1).unwrap();
        assert!(read(&ledger).is_err());
        file.set_len(FILE_LIMIT).unwrap();
        assert!(read(&ledger).is_ok());
    }

    /// TSK-1845 fault 6: a pipe named as a fragment is refused at once,
    /// never waited on; a link is never followed.
    #[cfg(unix)]
    #[test]
    fn a_pipe_or_a_link_is_refused_without_waiting() {
        let (dir, ledger) = ledger();
        write_lines(&ledger, "refusals.jsonl", b"");
        let fifo = ledger.join("refusals").join("refusals-ses-pipe.jsonl");
        assert!(std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success());
        let (send, receive) = std::sync::mpsc::channel();
        let reading = ledger.clone();
        // Nobody opens the write end of this FIFO, so a reader that opens it
        // blocks forever; sixty seconds proves refusal without waiting.
        std::thread::spawn(move || send.send(read(&reading).is_err()).unwrap());
        assert_eq!(
            receive.recv_timeout(std::time::Duration::from_secs(60)),
            Ok(true),
            "the pipe must be refused without waiting"
        );
        std::fs::remove_file(&fifo).unwrap();

        let outside = dir.path().join("outside.jsonl");
        std::fs::write(
            &outside,
            br#"{"event":"refusal_recording_started","timestamp":"2026-09-01T00:00:00Z"}
"#,
        )
        .unwrap();
        std::os::unix::fs::symlink(
            &outside,
            ledger.join("refusals").join("refusals-ses-l.jsonl"),
        )
        .unwrap();
        assert!(read(&ledger).is_err());
    }
}
