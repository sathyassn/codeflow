//! The order inside a repository (TSK-1838): an epic's `place` and a task's
//! `first` mark. Both are typed by a person; `codeflow work next` reads them
//! and never writes a calculated value back into a record.
//!
//! - `place` is a whole number in an epic's front matter; smaller goes first.
//! - `first: {by, reason, at}` marks one open task to go before everything
//!   else in this repository. `codeflow work first` sets and clears it. The
//!   mark ends by itself when the task is complete or cancelled.

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::lifecycle::Graph;
use super::RecordKind;

/// The front-matter key of an epic's place.
pub const PLACE_FIELD: &str = "place";
/// The front-matter key of a task's mark.
pub const FIRST_FIELD: &str = "first";

/// One person's mark that a task goes first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirstMark {
    /// Who set the mark.
    pub by: String,
    /// Why the task goes first.
    pub reason: String,
    /// When the mark was set: RFC 3339 UTC, `YYYY-MM-DDTHH:MM:SSZ`.
    pub at: String,
}

/// An epic's `place`: `Ok(None)` when absent or null, `Ok(Some(n))` for a
/// whole number, and the reason when the value is anything else.
///
/// # Errors
///
/// The reason when `place` is present but is not a whole number from 1 to
/// [`MAX_PLACE`].
pub fn parse_place(value: Option<&serde_yaml::Value>) -> Result<Option<u64>, String> {
    let refusal = || format!("place must be a whole number from 1 to {MAX_PLACE}");
    match value {
        None | Some(serde_yaml::Value::Null) => Ok(None),
        Some(serde_yaml::Value::Number(number)) => number
            .as_u64()
            .filter(|place| (1..=MAX_PLACE).contains(place))
            .map(Some)
            .ok_or_else(refusal),
        Some(_) => Err(refusal()),
    }
}

/// The largest place an epic can hold.
pub const MAX_PLACE: u64 = 1_000_000;

/// A task's `first` mark: `Ok(None)` when absent or null, the mark when it
/// holds exactly `by`, `reason` and `at` in the right form, and the reason
/// otherwise.
///
/// # Errors
///
/// The reason when the mark is present but malformed.
pub fn parse_first(value: Option<&serde_yaml::Value>) -> Result<Option<FirstMark>, String> {
    let mapping = match value {
        None | Some(serde_yaml::Value::Null) => return Ok(None),
        Some(serde_yaml::Value::Mapping(mapping)) => mapping,
        Some(_) => return Err("first must be a mapping with by, reason and at".to_string()),
    };
    for (name, _) in mapping {
        match name.as_str() {
            Some("by" | "reason" | "at") => {}
            _ => {
                return Err(format!(
                    "first holds an unknown key {}; only by, reason and at",
                    serde_yaml::to_string(name).unwrap_or_default().trim_end()
                ))
            }
        }
    }
    let text = |name: &str| {
        mapping
            .get(serde_yaml::Value::String(name.to_string()))
            .and_then(serde_yaml::Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| format!("first needs a non-empty {name}"))
    };
    let mark = FirstMark {
        by: text("by")?,
        reason: text("reason")?,
        at: text("at")?,
    };
    if !is_utc_timestamp(&mark.at) {
        return Err(format!(
            "first.at must be an RFC 3339 UTC time such as 2026-12-27T15:04:05Z, not {}",
            mark.at
        ));
    }
    Ok(Some(mark))
}

/// Whether `value` is `YYYY-MM-DDTHH:MM:SSZ` with plausible fields, the one
/// form `work first` writes; this fixed form also orders as text.
#[must_use]
pub fn is_utc_timestamp(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 20 {
        return false;
    }
    let digits = |range: std::ops::Range<usize>| bytes[range].iter().all(u8::is_ascii_digit);
    let number =
        |range: std::ops::Range<usize>| -> u32 { value[range].parse().unwrap_or(u32::MAX) };
    let shape = digits(0..4)
        && bytes[4] == b'-'
        && digits(5..7)
        && bytes[7] == b'-'
        && digits(8..10)
        && bytes[10] == b'T'
        && digits(11..13)
        && bytes[13] == b':'
        && digits(14..16)
        && bytes[16] == b':'
        && digits(17..19)
        && bytes[19] == b'Z';
    if !shape {
        return false;
    }
    let (year, month, day) = (number(0..4), number(5..7), number(8..10));
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days_in_month = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    (1..=days_in_month).contains(&day)
        && number(11..13) < 24
        && number(14..16) < 60
        && number(17..19) < 60
}

/// Whether a task status closes the task, which also ends its mark.
#[must_use]
pub fn is_closed(status: &str) -> bool {
    matches!(status, "complete" | "cancelled")
}

/// Set the `first` mark on an open task in the working tree, stamped with
/// the current UTC time; returns the record's path.
///
/// # Errors
///
/// Refuses an empty or multi-line `by` or `reason`, a missing task, a closed
/// task, or a record that does not read back with the mark.
pub fn set(repo_root: &Path, task_id: &str, by: &str, reason: &str) -> Result<PathBuf, String> {
    set_at(repo_root, task_id, by, reason, &super::now_rfc3339())
}

pub(crate) fn set_at(
    repo_root: &Path,
    task_id: &str,
    by: &str,
    reason: &str,
    at: &str,
) -> Result<PathBuf, String> {
    let by = one_line(by, "--by <name>")?;
    let reason = one_line(reason, "--reason <text>")?;
    let (relative, content) = open_task(repo_root, task_id)?;
    let mark = serde_json::json!({"by": by, "reason": reason, "at": at}).to_string();
    let proposed = super::status_verb::set_frontmatter_value(
        &without_field(&content, FIRST_FIELD)?,
        FIRST_FIELD,
        &mark,
    )?;
    let mark = FirstMark {
        by: by.to_string(),
        reason: reason.to_string(),
        at: at.to_string(),
    };
    checked_change(task_id, &content, &proposed, Some(&mark))?;
    write(repo_root, &relative, &content, &proposed)
}

/// Take the `first` mark away from a task in the working tree; returns the
/// record's path.
///
/// # Errors
///
/// Refuses a missing task or a task without a mark.
pub fn clear(repo_root: &Path, task_id: &str) -> Result<PathBuf, String> {
    let graph = Graph::from_worktree(repo_root)?;
    let record = graph
        .records
        .get(task_id)
        .filter(|record| record.kind == RecordKind::Task)
        .ok_or_else(|| format!("{task_id}: no such task record"))?;
    let before = front_matter(&record.content)
        .map_err(|why| format!("{task_id}: {why}; nothing was written"))?;
    if before
        .get(serde_yaml::Value::String(FIRST_FIELD.to_string()))
        .is_none_or(serde_yaml::Value::is_null)
    {
        return Err(format!("{task_id}: the task has no first mark"));
    }
    let proposed = without_field(&record.content, FIRST_FIELD)?;
    checked_change(task_id, &record.content, &proposed, None)?;
    write(repo_root, &record.path, &record.content, &proposed)
}

/// Whether the record's front matter holds a `first` mark that is not null,
/// as the normal reader reads it, however the key is written.
#[must_use]
pub fn holds_mark(content: &str) -> bool {
    front_matter(content).is_ok_and(|mapping| {
        mapping
            .get(serde_yaml::Value::String(FIRST_FIELD.to_string()))
            .is_some_and(|value| !value.is_null())
    })
}

/// The front matter of a task record as the normal reader reads it, with
/// YAML aliases resolved and merge keys applied.
fn front_matter(content: &str) -> Result<serde_yaml::Mapping, String> {
    let (yaml, _) = split_record(content).ok_or("the record has no closed front matter")?;
    let mut value = serde_yaml::from_str::<serde_yaml::Value>(yaml)
        .map_err(|error| format!("the front matter is not valid YAML: {error}"))?;
    value
        .apply_merge()
        .map_err(|error| format!("the front matter is not valid YAML: {error}"))?;
    match value {
        serde_yaml::Value::Mapping(mapping) => Ok(mapping),
        serde_yaml::Value::Null => Ok(serde_yaml::Mapping::new()),
        _ => Err("the front matter is not a mapping".to_string()),
    }
}

/// The front matter text and the body after it.
fn split_record(content: &str) -> Option<(&str, &str)> {
    let rest = content
        .strip_prefix("---\r\n")
        .or_else(|| content.strip_prefix("---\n"))?;
    let mut offset = 0;
    for line in rest.split_inclusive('\n') {
        if line
            .trim_end_matches(['\r', '\n'])
            .trim_end_matches([' ', '\t'])
            == "---"
        {
            return Some((&rest[..offset], &rest[offset..]));
        }
        offset += line.len();
    }
    None
}

/// Check a change of a task record's `first` mark before it is written
/// (TSK-1838): `after` must read with the normal record reader, hold
/// `first` exactly as `mark` says (no mark at all for `None`), and keep
/// every other front-matter field and the body as `before` has them, as
/// values, after aliases are resolved. A mark written as an explicit YAML
/// key (`? first`) or through an alias that the line edit cannot take out
/// fails here, so nothing is written.
///
/// # Errors
///
/// Why the change is refused; the record is left as it is.
pub(crate) fn checked_change(
    task_id: &str,
    before: &str,
    after: &str,
    mark: Option<&FirstMark>,
) -> Result<(), String> {
    let refuse = |why: String| Err(format!("{task_id}: {why}; nothing was written"));
    if let Err(why) = super::work_start::parse_record(after, RecordKind::Task) {
        return refuse(format!("the changed record would not read back ({why})"));
    }
    let old = match front_matter(before) {
        Ok(mapping) => mapping,
        Err(why) => return refuse(why),
    };
    let new = match front_matter(after) {
        Ok(mapping) => mapping,
        Err(why) => return refuse(format!("the changed record would not read back ({why})")),
    };
    let first = serde_yaml::Value::String(FIRST_FIELD.to_string());
    match (mark, parse_first(new.get(&first))) {
        (None, Ok(None)) => {}
        (None, _) => {
            return refuse(
                "the mark is still in the record after the change; it is written in a form this command cannot take out, such as an explicit `? first` key or an alias, so take it out by hand"
                    .to_string(),
            )
        }
        (Some(mark), Ok(Some(read))) if read == *mark => {}
        (Some(_), _) => return refuse("the mark does not read back from the record".to_string()),
    }
    let keys = old
        .keys()
        .chain(new.keys())
        .filter(|key| **key != first)
        .collect::<Vec<_>>();
    for key in keys {
        if old.get(key) != new.get(key) {
            let name = serde_yaml::to_string(key).unwrap_or_default();
            return refuse(format!(
                "the change would also alter the field {}; edit the record by hand",
                name.trim_end()
            ));
        }
    }
    if split_record(before).map(|(_, body)| body) != split_record(after).map(|(_, body)| body) {
        return refuse("the change would also alter the record body".to_string());
    }
    Ok(())
}

fn one_line<'a>(value: &'a str, flag: &str) -> Result<&'a str, String> {
    let value = value.trim();
    if value.is_empty() || value.contains(['\n', '\r']) {
        return Err(format!("a first mark needs {flag} on one line"));
    }
    Ok(value)
}

fn open_task(repo_root: &Path, task_id: &str) -> Result<(String, String), String> {
    let graph = Graph::from_worktree(repo_root)?;
    let record = graph
        .records
        .get(task_id)
        .filter(|record| record.kind == RecordKind::Task)
        .ok_or_else(|| format!("{task_id}: no such task record"))?;
    if is_closed(&record.status) {
        return Err(format!(
            "{task_id} is {}; a mark ends when its task is done or cancelled",
            record.status
        ));
    }
    Ok((record.path.clone(), record.content.clone()))
}

fn write(repo_root: &Path, relative: &str, before: &str, after: &str) -> Result<PathBuf, String> {
    super::status_verb::replace_if_unchanged(
        repo_root,
        relative,
        Sha256::digest(before.as_bytes()).as_slice(),
        after,
    )
    .map_err(|error| error.to_string())?;
    Ok(repo_root.join(relative))
}

/// The record without the top-level front-matter `key`, including any
/// indented lines that belong to it.
///
/// # Errors
///
/// Returns a message when the front matter is missing or not closed.
pub fn without_field(content: &str, key: &str) -> Result<String, String> {
    let lines: Vec<&str> = content.split('\n').collect();
    if lines
        .first()
        .map(|line| line.trim_end_matches([' ', '\t', '\r']))
        != Some("---")
    {
        return Err("record has no frontmatter".into());
    }
    let close = lines
        .iter()
        .skip(1)
        .position(|line| line.trim_end_matches([' ', '\t', '\r']) == "---")
        .map(|index| index + 1)
        .ok_or("record frontmatter is not closed")?;
    let mut kept = Vec::with_capacity(lines.len());
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index];
        if index > 0 && index < close && is_key_line(line, key) {
            // The field is its key line and the indented lines after it up
            // to its last data line; a comment or blank line after that
            // last data line is not part of the field and stays.
            let mut end = index + 1;
            let mut scan = index + 1;
            while scan < close
                && (lines[scan].starts_with([' ', '\t']) || lines[scan].trim().is_empty())
            {
                let text = lines[scan].trim();
                scan += 1;
                if !text.is_empty() && !text.starts_with('#') {
                    end = scan;
                }
            }
            index = end;
            continue;
        }
        kept.push(line);
        index += 1;
    }
    Ok(kept.join("\n"))
}

/// Whether `line` opens the top-level key `key`, written bare, in double or
/// in single quotes, with optional spaces before the colon.
fn is_key_line(line: &str, key: &str) -> bool {
    let rest = [key.to_string(), format!("\"{key}\""), format!("'{key}'")]
        .iter()
        .find_map(|spelled| line.strip_prefix(spelled.as_str()))
        .map(|rest| rest.trim_start_matches([' ', '\t']));
    rest.and_then(|rest| rest.strip_prefix(':'))
        .is_some_and(|after| after.is_empty() || after.starts_with([' ', '\t', '\r']))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn yaml(text: &str) -> serde_yaml::Value {
        serde_yaml::from_str(text).unwrap()
    }

    #[test]
    fn place_reads_whole_numbers_and_refuses_anything_else() {
        assert_eq!(parse_place(None), Ok(None));
        assert_eq!(parse_place(Some(&yaml("null"))), Ok(None));
        assert_eq!(parse_place(Some(&yaml("3"))), Ok(Some(3)));
        assert_eq!(parse_place(Some(&yaml("1000000"))), Ok(Some(1_000_000)));
        for bad in ["0", "1000001", "-1", "1.5", "\"2\"", "true", "[1]"] {
            assert!(parse_place(Some(&yaml(bad))).is_err(), "{bad}");
        }
    }

    #[test]
    fn first_needs_by_reason_and_a_utc_time() {
        let good = yaml("{by: ana, reason: outage, at: \"2026-12-27T15:04:05Z\"}");
        assert_eq!(
            parse_first(Some(&good)),
            Ok(Some(FirstMark {
                by: "ana".into(),
                reason: "outage".into(),
                at: "2026-12-27T15:04:05Z".into(),
            }))
        );
        assert_eq!(parse_first(None), Ok(None));
        for bad in [
            "{reason: outage, at: \"2026-12-27T15:04:05Z\"}",
            "{by: ana, at: \"2026-12-27T15:04:05Z\"}",
            "{by: ana, reason: \"  \", at: \"2026-12-27T15:04:05Z\"}",
            "{by: ana, reason: outage}",
            "{by: ana, reason: outage, at: \"2026-12-27 15:04\"}",
            "{by: ana, reason: outage, at: \"2026-13-27T15:04:05Z\"}",
            "{by: ana, reason: outage, at: \"2026-12-27T15:04:05Z\", place: 1}",
            "yes",
        ] {
            assert!(parse_first(Some(&yaml(bad))).is_err(), "{bad}");
        }
    }

    /// Review point 5: `at` is a real date and time.
    #[test]
    fn first_at_must_be_a_real_date_and_time() {
        for good in [
            "2028-02-29T00:00:00Z",
            "2026-12-31T23:59:59Z",
            "2000-02-29T12:00:00Z",
        ] {
            assert!(is_utc_timestamp(good), "{good}");
        }
        for bad in [
            "2026-02-30T10:00:00Z",
            "2026-02-29T10:00:00Z",
            "1900-02-29T10:00:00Z",
            "2026-04-31T10:00:00Z",
            "2026-12-27T24:00:00Z",
            "2026-12-27T10:00:60Z",
        ] {
            assert!(!is_utc_timestamp(bad), "{bad}");
        }
    }

    /// Review point 1 of the last look: a quoted key goes, and so does every
    /// line of the field, but nothing after it.
    #[test]
    fn without_field_takes_out_exactly_the_lines_of_the_field() {
        for key in ["\"first\"", "'first'", "first "] {
            let record = format!(
                "---\nid: TSK-001\n{key}: {{by: ana, reason: x, at: \"2026-12-27T10:00:00Z\"}}\nstatus: todo\n---\n"
            );
            assert_eq!(
                without_field(&record, "first").unwrap(),
                "---\nid: TSK-001\nstatus: todo\n---\n",
                "{key}"
            );
        }
        let commented = "---\nid: TSK-001\nfirst: {by: ana, reason: x, at: \"2026-12-27T10:00:00Z\"}\n  # kept: a note on the next field\nstatus: todo\n---\n";
        assert_eq!(
            without_field(commented, "first").unwrap(),
            "---\nid: TSK-001\n  # kept: a note on the next field\nstatus: todo\n---\n"
        );
        let block = "---\nid: TSK-001\nfirst:\n  by: ana\n  # inside\n  reason: x\n\n  # after\nfirsts: 1\nstatus: todo\n---\n";
        assert_eq!(
            without_field(block, "first").unwrap(),
            "---\nid: TSK-001\n\n  # after\nfirsts: 1\nstatus: todo\n---\n"
        );
    }

    #[test]
    fn without_field_drops_a_block_mark_and_keeps_the_rest() {
        let record =
            "---\nid: TSK-001\nfirst:\n  by: ana\n  reason: x\nstatus: todo\n---\n\nfirst: body\n";
        assert_eq!(
            without_field(record, "first").unwrap(),
            "---\nid: TSK-001\nstatus: todo\n---\n\nfirst: body\n"
        );
    }

    fn task_record(fields: &str) -> String {
        format!(
            "---\nid: TSK-001\nepic_id: EPC-001\nstandalone_reason: null\nintegration_target: main\ntitle: \"work\"\nstatus: todo\nwork_type: feat\nspecs: []\ndepends_on: []\n{fields}created: 2026-09-27\n---\n\n# TSK-001\n"
        )
    }

    /// Outside read point 6 (AC-5, AC-6): each change is read back with the
    /// normal reader and compared field by field; a mark the line edit cannot
    /// take out (an explicit `? first` key), a change that breaks an alias,
    /// or a change to any other field is refused and nothing is written.
    #[test]
    fn a_mark_change_is_read_back_and_compared_before_anything_is_written() {
        let at = "2026-12-27T10:00:00Z";
        let mark = FirstMark {
            by: "ana".into(),
            reason: "outage".into(),
            at: at.into(),
        };
        let inline = format!("first: {{by: ana, reason: outage, at: \"{at}\"}}\n");
        let marked = task_record(&inline);
        let plain = task_record("");

        // A clean clear and a clean set pass.
        let cleared = without_field(&marked, FIRST_FIELD).unwrap();
        assert_eq!(cleared, plain);
        assert_eq!(checked_change("TSK-001", &marked, &cleared, None), Ok(()));
        assert_eq!(
            checked_change("TSK-001", &plain, &marked, Some(&mark)),
            Ok(())
        );
        assert!(holds_mark(&marked) && !holds_mark(&plain));

        // An explicit key stays after the line edit: refused.
        let explicit = task_record(&format!(
            "? first\n: {{by: ana, reason: outage, at: \"{at}\"}}\n"
        ));
        assert!(holds_mark(&explicit));
        let kept = without_field(&explicit, FIRST_FIELD).unwrap();
        let error = checked_change("TSK-001", &explicit, &kept, None).unwrap_err();
        assert!(error.contains("still in the record"), "{error}");
        assert!(error.contains("nothing was written"), "{error}");

        // An anchor on the mark that another field uses: taking the mark
        // out breaks the alias, so the record would not read back.
        let anchored = task_record(&format!(
            "first: &mark {{by: ana, reason: outage, at: \"{at}\"}}\nnote: *mark\n"
        ));
        let broken = without_field(&anchored, FIRST_FIELD).unwrap();
        let error = checked_change("TSK-001", &anchored, &broken, None).unwrap_err();
        assert!(error.contains("would not read back"), "{error}");

        // Any other field that differs is refused, and so is a wrong mark.
        let retitled = cleared.replace("title: \"work\"", "title: \"other\"");
        let error = checked_change("TSK-001", &marked, &retitled, None).unwrap_err();
        assert!(error.contains("field title"), "{error}");
        let other = FirstMark {
            by: "bo".into(),
            ..mark.clone()
        };
        let error = checked_change("TSK-001", &plain, &marked, Some(&other)).unwrap_err();
        assert!(error.contains("does not read back"), "{error}");
        let body = format!("{cleared}\nmore\n");
        let error = checked_change("TSK-001", &marked, &body, None).unwrap_err();
        assert!(error.contains("body"), "{error}");
    }
}
