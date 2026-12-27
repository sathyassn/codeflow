//! What a clone holds of one branch and how old that is, read without a
//! write (TSK-1796): the ref, its newest reflog entry and the last
//! `FETCH_HEAD`. `work start --no-fetch` reports it so a caller can apply
//! its own age limit; CodeFlow sets none.

use std::io::Read as _;
use std::path::Path;
use std::time::UNIX_EPOCH;

use git2::Repository;

/// The largest `FETCH_HEAD` read; a longer file is judged by its first part.
const FETCH_HEAD_LIMIT: u64 = 1024 * 1024;

/// One branch as this clone holds it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HeldCopy {
    /// The name asked for, such as `main` or `origin/main`.
    pub name: String,
    /// The full ref read, such as `refs/remotes/origin/main`.
    pub reference: String,
    /// The commit the ref names; `None` when the ref is absent.
    pub commit: Option<String>,
    /// Seconds since the Unix epoch of the ref's newest reflog entry: when
    /// this clone last changed it. `None` without a reflog.
    pub updated_at: Option<u64>,
    /// Seconds since the Unix epoch when `FETCH_HEAD` was last written: the
    /// last fetch of any ref. `None` when nothing was ever fetched.
    pub fetched_at: Option<u64>,
    /// Whether that last fetch brought this branch at the commit held now.
    pub fetch_named_it: bool,
}

impl HeldCopy {
    /// The age of the copy at `now` and what it is measured from: the last
    /// fetch when that fetch named this branch at its present commit, else
    /// the newest reflog entry, else unknown.
    #[must_use]
    pub fn age(&self, now: u64) -> (Option<u64>, Option<&'static str>) {
        match (self.fetch_named_it, self.fetched_at, self.updated_at) {
            (true, Some(at), _) => (Some(now.saturating_sub(at)), Some("last_fetch")),
            (_, _, Some(at)) => (Some(now.saturating_sub(at)), Some("reflog")),
            _ => (None, None),
        }
    }
}

/// What `repo` holds of the branch `name`.
///
/// A name starting with a configured remote reads that remote's tracking
/// ref; any other name reads the local branch, or a tracking ref of that
/// name when no local branch has it.
///
/// # Errors
///
/// Returns why the ref, its reflog or `FETCH_HEAD` cannot be read. An absent
/// ref, reflog or `FETCH_HEAD` is no error.
pub fn held_copy(repo: &Repository, name: &str) -> Result<HeldCopy, String> {
    let reference = full_ref(repo, name)?;
    let commit = ref_commit(repo, &reference)?;
    let updated_at = newest_reflog_time(repo, &reference)?;
    let (fetched_at, fetch_named_it) = last_fetch(
        repo,
        super::work_start::logical_target(name),
        commit.as_deref(),
    )?;
    Ok(HeldCopy {
        name: name.to_string(),
        reference,
        commit,
        updated_at,
        fetched_at,
        fetch_named_it,
    })
}

/// The part of a reflog read: its newest entry is its last line.
const REFLOG_TAIL: u64 = 64 * 1024;

/// The time of the newest entry of the reflog of `reference`, read as a
/// file without libgit2: libgit2 creates a missing reflog and its folders
/// when asked to read one, and this read must write nothing (TSK-1796).
/// `None` when there is no reflog file. A ref of one worktree (`HEAD`,
/// `refs/bisect/`, `refs/worktree/`, `refs/rewritten/`) keeps its reflog in
/// that worktree's git folder; every other ref in the common one.
///
/// # Errors
///
/// Returns why a reflog that is there cannot be read, or that it is no
/// regular file.
pub fn newest_reflog_time(repo: &Repository, reference: &str) -> Result<Option<u64>, String> {
    let per_worktree = reference == "HEAD"
        || ["refs/bisect/", "refs/worktree/", "refs/rewritten/"]
            .iter()
            .any(|prefix| reference.starts_with(prefix));
    let dir = if per_worktree {
        repo.path()
    } else {
        repo.commondir()
    };
    let path = dir.join("logs").join(reference);
    let Some(read) = read_regular(&path, Part::Tail(REFLOG_TAIL))? else {
        return Ok(None);
    };
    Ok(last_entry_time(&read.bytes))
}

/// The time of the last entry of a reflog text. Each entry is
/// `<old> <new> <name> <<email>> <seconds> <zone> TAB <message>`, the format
/// git writes; a last line of another shape gives no time.
fn last_entry_time(bytes: &[u8]) -> Option<u64> {
    let line = bytes
        .rsplit(|byte| *byte == b'\n')
        .find(|line| !line.is_empty())?;
    let head = line.split(|byte| *byte == b'\t').next()?;
    let after = head.rsplit(|byte| *byte == b'>').next()?;
    let seconds = after
        .split(|byte| *byte == b' ')
        .find(|field| !field.is_empty())?;
    if !seconds.iter().all(u8::is_ascii_digit) {
        return None;
    }
    seconds.iter().try_fold(0u64, |total, digit| {
        total
            .checked_mul(10)
            .and_then(|total| total.checked_add(u64::from(digit - b'0')))
    })
}

/// Which part of a file [`read_regular`] reads.
#[derive(Debug, Clone, Copy)]
pub enum Part {
    /// At most this many bytes from the start.
    Head(u64),
    /// At most this many bytes before the end.
    Tail(u64),
}

/// A regular file as read, with the time the opened file was last written.
#[derive(Debug)]
pub struct Read {
    pub bytes: Vec<u8>,
    /// Seconds since the Unix epoch; `None` when the system gives no time.
    pub modified: Option<u64>,
}

/// Read part of the regular file at `path`; `None` only when it is proven
/// absent. A link is never followed and a FIFO or device never blocks: the
/// entry is checked without following it, opened without following a link
/// and without blocking, and the opened file is checked again before any
/// byte is read.
///
/// # Errors
///
/// Returns why the file cannot be read, or that it is no regular file.
pub fn read_regular(path: &Path, part: Part) -> Result<Option<Read>, String> {
    use std::io::{Seek as _, SeekFrom};
    let shown = path.display();
    let Some(entry) = crate::absence::symlink_metadata_optional(path)
        .map_err(|error| format!("{shown} cannot be read: {error}"))?
    else {
        return Ok(None);
    };
    if !entry.is_file() {
        return Err(format!("{shown} is not a regular file"));
    }
    let mut file = open_without_following(path)
        .map_err(|error| format!("{shown} cannot be opened: {error}"))?;
    let opened = file
        .metadata()
        .map_err(|error| format!("{shown} cannot be read: {error}"))?;
    if !opened.is_file() {
        return Err(format!("{shown} is not a regular file"));
    }
    let modified = match opened.modified() {
        Ok(time) => time
            .duration_since(UNIX_EPOCH)
            .ok()
            .map(|since| since.as_secs()),
        Err(error) => return Err(format!("{shown} has no time: {error}")),
    };
    let limit = match part {
        Part::Head(limit) => limit,
        Part::Tail(limit) => {
            if opened.len() > limit {
                let back = i64::try_from(limit).map_err(|error| format!("{shown}: {error}"))?;
                file.seek(SeekFrom::End(-back))
                    .map_err(|error| format!("{shown} cannot be read: {error}"))?;
            }
            limit
        }
    };
    let mut bytes = Vec::new();
    file.take(limit)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("{shown} cannot be read: {error}"))?;
    Ok(Some(Read { bytes, modified }))
}

#[cfg(unix)]
fn open_without_following(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt as _;
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
}

/// Windows has no FIFO in the file system; the entry was checked without
/// following a link, and the opened file is checked again.
#[cfg(not(unix))]
fn open_without_following(path: &Path) -> std::io::Result<std::fs::File> {
    std::fs::File::open(path)
}

/// The commit `reference` names; `None` only when the ref is absent.
fn ref_commit(repo: &Repository, reference: &str) -> Result<Option<String>, String> {
    match repo.find_reference(reference) {
        Ok(found) => match found.peel_to_commit() {
            Ok(commit) => Ok(Some(commit.id().to_string())),
            Err(error) => Err(format!("{reference} names no commit: {}", error.message())),
        },
        Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(None),
        Err(error) => Err(format!("{reference} cannot be read: {}", error.message())),
    }
}

fn full_ref(repo: &Repository, name: &str) -> Result<String, String> {
    if name.starts_with("refs/") {
        return Ok(name.to_string());
    }
    let local = format!("refs/heads/{name}");
    if let Some((remote, _)) = name.split_once('/') {
        let tracking = format!("refs/remotes/{name}");
        let configured = match repo.find_remote(remote) {
            Ok(_) => true,
            Err(error) if error.code() == git2::ErrorCode::NotFound => false,
            Err(error) if error.class() == git2::ErrorClass::Config => false,
            Err(error) => {
                return Err(format!(
                    "remote '{remote}' cannot be read: {}",
                    error.message()
                ))
            }
        };
        if configured
            || (ref_commit(repo, &local)?.is_none() && ref_commit(repo, &tracking)?.is_some())
        {
            return Ok(tracking);
        }
    }
    Ok(local)
}

/// When `FETCH_HEAD` was last written, and whether it names `branch` at
/// `commit`. A linked worktree keeps its own `FETCH_HEAD`, so both it and
/// the common one are read and the newer counts.
fn last_fetch(
    repo: &Repository,
    branch: &str,
    commit: Option<&str>,
) -> Result<(Option<u64>, bool), String> {
    let mut newest: Option<(u64, std::path::PathBuf)> = None;
    for dir in [repo.path(), repo.commondir()] {
        let path = dir.join("FETCH_HEAD");
        let Some(metadata) = crate::absence::metadata_optional(&path)
            .map_err(|error| format!("{} cannot be read: {error}", path.display()))?
        else {
            continue;
        };
        let modified = match metadata.modified() {
            Ok(modified) => modified,
            Err(error) => return Err(format!("{} has no time: {error}", path.display())),
        };
        let at = modified
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        let newer = match &newest {
            Some((seen, _)) => at > *seen,
            None => true,
        };
        if newer {
            newest = Some((at, path));
        }
    }
    let Some((at, path)) = newest else {
        return Ok((None, false));
    };
    let Some(commit) = commit else {
        return Ok((Some(at), false));
    };
    Ok((
        Some(at),
        names_branch(&read_fetch_head(&path)?, branch, commit),
    ))
}

fn read_fetch_head(path: &Path) -> Result<String, String> {
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) => return Err(format!("{} cannot be opened: {error}", path.display())),
    };
    let mut text = String::new();
    match file.take(FETCH_HEAD_LIMIT).read_to_string(&mut text) {
        Ok(_) => Ok(text),
        Err(error) => Err(format!("{} cannot be read: {error}", path.display())),
    }
}

/// Whether a `FETCH_HEAD` text names `branch` at `commit`. Each line is
/// `<commit> TAB [not-for-merge] TAB branch '<name>' of <url>`, the format
/// git writes; a line of another shape names nothing.
fn names_branch(text: &str, branch: &str, commit: &str) -> bool {
    let wanted = format!("branch '{branch}' of ");
    text.split('\n').any(|line| {
        let mut fields = line.splitn(3, '\t');
        fields.next() == Some(commit) && fields.nth(1).is_some_and(|what| what.starts_with(&wanted))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fetch_head_names_a_branch_only_at_its_commit() {
        let text =
            "abc\t\tbranch 'main' of /remote\ndef\tnot-for-merge\tbranch 'other' of /remote\n";
        assert!(names_branch(text, "main", "abc"));
        assert!(names_branch(text, "other", "def"));
        assert!(!names_branch(text, "main", "def"));
        assert!(!names_branch(text, "mai", "abc"));
    }

    #[test]
    fn the_last_reflog_entry_gives_the_time() {
        let log =
            b"0000 1111 t <t@x> 100 +0000\tcommit: one\n1111 2222 t <t@x> 250 -0500\tcommit: two\n";
        assert_eq!(last_entry_time(log), Some(250));
        assert_eq!(last_entry_time(b""), None);
        assert_eq!(last_entry_time(b"garbage without a time\n"), None);
    }

    #[test]
    fn a_missing_reflog_is_none_and_creates_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(dir.path()).unwrap();
        assert_eq!(newest_reflog_time(&repo, "refs/heads/none").unwrap(), None);
        assert!(!dir.path().join(".git/logs/refs/heads/none").exists());
    }

    #[test]
    fn age_prefers_a_fetch_that_named_the_branch() {
        let copy = HeldCopy {
            updated_at: Some(10),
            fetched_at: Some(90),
            fetch_named_it: true,
            ..HeldCopy::default()
        };
        assert_eq!(copy.age(100), (Some(10), Some("last_fetch")));
        let unnamed = HeldCopy {
            fetch_named_it: false,
            ..copy
        };
        assert_eq!(unnamed.age(100), (Some(90), Some("reflog")));
        assert_eq!(HeldCopy::default().age(100), (None, None));
    }
}
