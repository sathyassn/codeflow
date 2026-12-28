//! Work boards: the `board/v1` export of a repository's goal and work, with
//! every state calculated from Git, test runs and review records
//! (ADR-NNNN, `docs/architecture/work-boards.md`).
//!
//! - `model`: the goal record and the shared result types (goal-record
//!   session).
//! - `goal`: reads and checks `project-management/goal.md` (goal-record
//!   session).
//! - `merge`: finds each task's merge on `main`.
//! - `state`: calculates states from facts; pure.
//! - `export`: reads the sources and builds the document.
//! - `online`: adds the host's facts.
//! - `people`: the `[people]` setting of the repository.
//! - `doc`: the `board/v1` types, canonical form and digest.

pub mod check;
pub mod doc;
pub mod export;
pub mod goal;
pub mod merge;
pub mod model;
pub mod online;
pub mod people;
pub mod schema;
pub mod state;

/// Sort key for record ids: the prefix, then the number as a number, so
/// `TSK-99` sorts before `TSK-100`. An id without a number sorts by text
/// after numbered ids of the same prefix.
#[must_use]
pub fn id_order(id: &str) -> (&str, u64, &str) {
    match id.split_once('-') {
        Some((prefix, rest)) => match rest.parse::<u64>() {
            Ok(number) => (prefix, number, ""),
            Err(_) => (prefix, u64::MAX, rest),
        },
        None => (id, u64::MAX, ""),
    }
}

/// The most bytes the board reads from one task or epic record, the goal
/// record or a count file: 4 MiB.
pub const FILE_LIMIT: u64 = 4 * 1024 * 1024;

/// The file at `path`, read with [`crate::nofollow::read_at_most`] under
/// [`FILE_LIMIT`].
///
/// # Errors
/// When the file cannot be opened or read, or is larger than the limit.
pub fn read_limited(path: &std::path::Path) -> std::io::Result<Vec<u8>> {
    crate::nofollow::read_at_most(&mut std::fs::File::open(path)?, FILE_LIMIT)
}

/// The regular file `relative` inside the checkout at `root`, read under
/// [`FILE_LIMIT`]. The path is walked one part at a time from the root and
/// no part may be a symbolic link or junction (`crate::contained`). The
/// root itself is trusted.
///
/// # Errors
/// When a part of the path is a link, the file is not a regular file, it
/// cannot be read, or it is larger than the limit.
pub fn read_in_checkout(root: &std::path::Path, relative: &str) -> std::io::Result<Vec<u8>> {
    let mut file = crate::contained::Tree::open(root)?.open_regular(relative)?;
    crate::nofollow::read_at_most(&mut file, FILE_LIMIT)
}

/// Why a record file is not read: its name is not UTF-8.
pub(crate) const NAME_NOT_UTF8: &str =
    "the file name is not UTF-8; CodeFlow reads a record only by a name it can match";

/// The path of `path` inside `root`, joined with `/` as the contained walk
/// reads it. `Err` holds the shown form of a path with a part that is not
/// UTF-8: such a file is named as damaged and never read through a decoded
/// name, which could be the name of another file. A path outside `root` is
/// returned as it displays.
///
/// # Errors
/// When a part of the path inside `root` is not UTF-8.
pub(crate) fn checkout_relative(
    root: &std::path::Path,
    path: &std::path::Path,
) -> Result<String, String> {
    let Ok(inside) = path.strip_prefix(root) else {
        return Ok(path.display().to_string());
    };
    let parts: Vec<&[u8]> = inside
        .components()
        .map(|part| part.as_os_str().as_encoded_bytes())
        .collect();
    // The separators are joined on the bytes; a name that is not UTF-8 is
    // shown as its bytes (`\xff`), so two such names never read the same.
    String::from_utf8(parts.join(&b'/')).map_err(|error| {
        crate::git::GitName::from_vec(error.into_bytes())
            .display()
            .to_string()
    })
}

/// Refuse a tree entry at `path` on `commit` that is a symbolic link: its
/// blob holds the link's target, never the record.
///
/// # Errors
/// When the entry is a symbolic link.
pub fn refuse_link_entry(
    entry: &git2::TreeEntry<'_>,
    path: &str,
    commit: git2::Oid,
) -> Result<(), String> {
    if entry.filemode() == i32::from(git2::FileMode::Link) {
        return Err(format!(
            "{path} at {commit} is a symbolic link; CodeFlow never reads records through one"
        ));
    }
    Ok(())
}

/// A Git failure in fixed words. Git's message can hold a path outside the
/// repository, so it is never shown; a shallow clone and a history overlay,
/// which the guarded history refuses, are named, and anything else by its
/// error code.
#[must_use]
pub fn git_reason(error: &git2::Error) -> String {
    let message = error.message();
    if message.contains("is shallow") {
        "this clone is shallow; fetch its full history".to_string()
    } else if message.contains("overlays its recorded history") {
        "this clone overlays its recorded history; remove it or judge from a clean clone"
            .to_string()
    } else {
        format!("Git cannot read it ({:?})", error.code())
    }
}

/// The words that replace a part of a text the board does not show.
pub const LEFT_OUT: &str = "[left out]";

/// `text` as the board may show it, and whether a part was left out. A word
/// that is an absolute path in a person's folder, or that the secret check
/// refuses (`coord::text::secret_shaped`), becomes [`LEFT_OUT`]; a line the
/// secret check still refuses after that becomes [`LEFT_OUT`] whole. Words
/// are split on spaces, quotes, backticks, brackets and commas. A text in
/// which the secret check, after its own normalisation, finds a private-key
/// header (`coord::text::holds_private_key_header`) becomes [`LEFT_OUT`]
/// whole: the lines of the key that follow it are not secret-shaped one by
/// one, and no attempt is made to find where the block ends. Prose that
/// only mentions a private key stays as it is.
#[must_use]
pub fn shareable_text(text: &str) -> (String, bool) {
    if crate::coord::text::holds_private_key_header(text) {
        return (LEFT_OUT.to_string(), true);
    }
    let mut left_out = false;
    let lines: Vec<String> = text
        .split('\n')
        .map(|line| {
            let mut out = String::with_capacity(line.len());
            let mut word = String::new();
            let mut flush = |word: &mut String, out: &mut String| {
                if !word.is_empty() {
                    if personal_path(word) || crate::coord::text::secret_shaped(word) {
                        out.push_str(LEFT_OUT);
                        left_out = true;
                    } else {
                        out.push_str(word);
                    }
                    word.clear();
                }
            };
            for c in line.chars() {
                if c.is_whitespace()
                    || matches!(
                        c,
                        '`' | '"' | '\'' | ',' | '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>'
                    )
                {
                    flush(&mut word, &mut out);
                    out.push(c);
                } else {
                    word.push(c);
                }
            }
            flush(&mut word, &mut out);
            if crate::coord::text::secret_shaped(&out) {
                left_out = true;
                LEFT_OUT.to_string()
            } else {
                out
            }
        })
        .collect();
    (lines.join("\n"), left_out)
}

/// Whether `word` holds an absolute path in a person's folder: under
/// `/Users/`, `/home/`, `/root/` or a macOS per-user temporary folder, a
/// Windows `X:\Users\`, or the home folder written as `~` or `$HOME`. The
/// folder must start the path, so `src/home/page.rs` is not one. A web
/// address is not a path.
fn personal_path(word: &str) -> bool {
    let lower = word.to_ascii_lowercase();
    let path = lower.strip_prefix("file://").unwrap_or(&lower);
    if path.contains("://") {
        return false;
    }
    let path = path.replace('\\', "/");
    let starts_a_path = |index: usize| {
        path[..index]
            .chars()
            .next_back()
            .is_none_or(|c| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/')))
    };
    path == "~"
        || path.starts_with("~/")
        || path.starts_with("$home")
        || path.starts_with("${home}")
        || [
            "/users/",
            "/home/",
            "/root/",
            "/var/folders/",
            "/private/var/folders/",
        ]
        .iter()
        .any(|folder| {
            path.match_indices(folder)
                .any(|(index, _)| starts_a_path(index))
        })
}

/// The bytes of the Git blob `oid`, under [`FILE_LIMIT`]. The size comes
/// from the object header, so a larger blob is refused before it is read,
/// with the same words [`read_limited`] gives for a file.
///
/// # Errors
/// When the object cannot be read, is not a blob, or is larger than the
/// limit.
pub fn read_blob_limited(repo: &git2::Repository, oid: git2::Oid) -> Result<Vec<u8>, String> {
    let (size, kind) = repo
        .odb()
        .and_then(|odb| odb.read_header(oid))
        .map_err(|failure| format!("the file cannot be read from Git ({:?})", failure.code()))?;
    if kind != git2::ObjectType::Blob {
        return Err(format!("{oid} is not a file"));
    }
    if u64::try_from(size).map_or(true, |size| size > FILE_LIMIT) {
        return Err(format!("the file is larger than {FILE_LIMIT} bytes"));
    }
    repo.find_blob(oid)
        .map(|blob| blob.content().to_vec())
        .map_err(|failure| format!("the file cannot be read from Git ({:?})", failure.code()))
}

/// The epoch seconds of `text` in the one time form the board writes,
/// `YYYY-MM-DDTHH:MM:SSZ`, UTC. `None` for any other form and for a date
/// or time that does not exist, such as 2026-02-30 or 24:00:00.
#[must_use]
pub fn utc_second_secs(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    let shaped = bytes.len() == 20
        && bytes.iter().enumerate().all(|(at, byte)| match at {
            4 | 7 => *byte == b'-',
            10 => *byte == b'T',
            13 | 16 => *byte == b':',
            19 => *byte == b'Z',
            _ => byte.is_ascii_digit(),
        });
    if !shaped {
        return None;
    }
    let number = |from: usize, to: usize| text[from..to].parse::<i64>().ok();
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    let (hour, minute, second) = (number(11, 13)?, number(14, 16)?, number(17, 19)?);
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let days_in_month = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    if year < 1970 || day < 1 || day > days_in_month || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    // Days from 1970-01-01 to the date (the civil-from-days inverse).
    let (y, m) = if month <= 2 {
        (year - 1, month + 9)
    } else {
        (year, month - 3)
    };
    let era = y.div_euclid(400);
    let year_of_era = y - era * 400;
    let day_of_year = (153 * m + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;
    Some(days * 86_400 + hour * 3_600 + minute * 60 + second)
}

/// Lower-case hex of `bytes`.
#[must_use]
pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut out, byte| {
            let _ = write!(out, "{byte:02x}");
            out
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_sort_by_number() {
        let mut ids = vec!["TSK-1741", "TSK-99", "TSK-100", "EPC-064"];
        ids.sort_by(|a, b| id_order(a).cmp(&id_order(b)));
        assert_eq!(ids, vec!["EPC-064", "TSK-99", "TSK-100", "TSK-1741"]);
    }

    #[test]
    fn a_utc_second_reads_only_a_time_that_exists() {
        assert_eq!(utc_second_secs("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(utc_second_secs("2026-12-26T00:00:00Z"), Some(1_798_243_200));
        assert_eq!(utc_second_secs("2024-02-29T12:00:00Z"), Some(1_709_208_000));
        for wrong in [
            "2026-02-30T00:00:00Z",
            "2025-02-29T00:00:00Z",
            "2026-13-01T00:00:00Z",
            "2026-00-10T00:00:00Z",
            "2026-12-26T24:00:00Z",
            "2026-12-26T23:60:00Z",
            "2026-12-26T23:59:60Z",
            "2026-12-26 00:00:00Z",
            "2026-12-26T00:00:00",
        ] {
            assert_eq!(utc_second_secs(wrong), None, "{wrong}");
        }
        for seconds in [0_u64, 951_782_400, 1_709_208_000, 1_798_243_199] {
            let text = crate::registry::rfc3339_from_epoch_secs(seconds);
            assert_eq!(
                utc_second_secs(&text),
                i64::try_from(seconds).ok(),
                "{text}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_record_path_that_is_not_utf8_is_refused_never_decoded() {
        use std::os::unix::ffi::OsStrExt;
        let root = std::path::Path::new("/repo");
        assert_eq!(
            checkout_relative(root, &root.join("project-management/tasks/TSK-1.md")),
            Ok("project-management/tasks/TSK-1.md".to_string())
        );
        let odd = root
            .join("project-management/tasks")
            .join(std::ffi::OsStr::from_bytes(b"TSK-1\xff.md"));
        assert_eq!(
            checkout_relative(root, &odd),
            Err("project-management/tasks/TSK-1\\xff.md".to_string())
        );
    }
}
