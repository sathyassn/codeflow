//! What a clone holds of one branch and how old that is, read without a
//! write (TSK-1796): the ref, its newest reflog entry and the last
//! `FETCH_HEAD`. `work start --no-fetch` reports it so a caller can apply
//! its own age limit; CodeFlow sets none.

use std::collections::BTreeSet;
use std::io::Read as _;
use std::path::Path;
use std::time::UNIX_EPOCH;

use git2::Repository;

/// The largest `FETCH_HEAD` read; a longer one leaves the age unknown.
const FETCH_HEAD_LIMIT: u64 = 1024 * 1024;

/// One branch as this clone holds it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HeldCopy {
    /// The name asked for, such as `main` or `origin/main`.
    pub name: String,
    /// The full ref read, such as `refs/remotes/origin/main`.
    pub reference: String,
    /// The remote whose tracking ref this is; `None` for a local branch.
    pub remote: Option<String>,
    /// The commit the ref names; `None` when the ref is absent.
    pub commit: Option<String>,
    /// Seconds since the Unix epoch of the ref's newest reflog entry: when
    /// this clone last changed it. `None` without a reflog.
    pub updated_at: Option<u64>,
    /// Seconds since the Unix epoch when `FETCH_HEAD` was last written, read
    /// only for a remote's tracking ref. `None` when it is not read or not
    /// there.
    pub fetched_at: Option<u64>,
    /// Whether `FETCH_HEAD` holds exactly one row for this branch, from this
    /// remote's address, at the commit the tracking ref holds now, and rows
    /// of no other remote.
    pub fetch_named_it: bool,
    /// Why the age is unknown although `FETCH_HEAD` is there: it names the
    /// branch twice, holds rows of more than one remote, is cut short, or
    /// cannot be read as text.
    pub age_problem: Option<String>,
}

impl HeldCopy {
    /// The age of the copy at `now` and what it is measured from: the time
    /// `FETCH_HEAD` was written, when it names this branch as
    /// [`HeldCopy::fetch_named_it`] says; else the newest reflog entry; else
    /// unknown. An [`HeldCopy::age_problem`] leaves it unknown.
    #[must_use]
    pub fn age(&self, now: u64) -> (Option<u64>, Option<&'static str>) {
        if self.age_problem.is_some() {
            return (None, None);
        }
        match (self.fetch_named_it, self.fetched_at, self.updated_at) {
            (true, Some(at), _) => (Some(now.saturating_sub(at)), Some("last_fetch")),
            (_, _, Some(at)) => (Some(now.saturating_sub(at)), Some("reflog")),
            _ => (None, None),
        }
    }

    /// The time the age is measured from, for each basis of
    /// [`HeldCopy::age`]: the modification time of the `FETCH_HEAD` file,
    /// or the time written in the newest reflog entry.
    #[must_use]
    pub fn measured_from(basis: Option<&str>) -> Option<&'static str> {
        match basis {
            Some("last_fetch") => Some("fetch_head_file_time"),
            Some("reflog") => Some("reflog_entry_time"),
            _ => None,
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
/// Returns why the ref, its reflog or `FETCH_HEAD` cannot be read, or that
/// one of them is no regular file. An absent ref, reflog or `FETCH_HEAD` is
/// no error.
pub fn held_copy(repo: &Repository, name: &str) -> Result<HeldCopy, String> {
    let (reference, remote) = full_ref(repo, name)?;
    let commit = ref_commit(repo, &reference)?;
    let updated_at = newest_reflog_time(repo, &reference)?;
    let mut copy = HeldCopy {
        name: name.to_string(),
        reference,
        remote,
        commit,
        updated_at,
        ..HeldCopy::default()
    };
    if let (Some(remote), Some(commit)) = (copy.remote.clone(), copy.commit.clone()) {
        let branch = copy
            .reference
            .strip_prefix(&format!("refs/remotes/{remote}/"))
            .unwrap_or_default()
            .to_string();
        let fetch = last_fetch(repo, &remote, &branch, &commit)?;
        copy.fetched_at = fetch.at;
        copy.fetch_named_it = fetch.named;
        copy.age_problem = fetch.problem;
    }
    Ok(copy)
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

/// The full ref `name` reads and the remote it tracks, if any.
fn full_ref(repo: &Repository, name: &str) -> Result<(String, Option<String>), String> {
    if let Some(rest) = name.strip_prefix("refs/remotes/") {
        let remote = rest.split_once('/').map(|(remote, _)| remote.to_string());
        return Ok((name.to_string(), remote));
    }
    if name.starts_with("refs/") {
        return Ok((name.to_string(), None));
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
            return Ok((tracking, Some(remote.to_string())));
        }
    }
    Ok((local, None))
}

/// What the last `FETCH_HEAD` says about one remote branch.
#[derive(Debug, Default, PartialEq, Eq)]
struct Fetch {
    at: Option<u64>,
    named: bool,
    problem: Option<String>,
}

/// When `FETCH_HEAD` was last written, and whether it names `branch` of
/// `remote` at `commit`. A linked worktree keeps its own `FETCH_HEAD`, so
/// both it and the common one are read and the newer counts.
fn last_fetch(
    repo: &Repository,
    remote: &str,
    branch: &str,
    commit: &str,
) -> Result<Fetch, String> {
    let mut newest: Option<Read> = None;
    for dir in [repo.path(), repo.commondir()] {
        if let Some(read) = read_regular(&dir.join("FETCH_HEAD"), Part::Head(FETCH_HEAD_LIMIT + 1))?
        {
            let newer = match &newest {
                Some(seen) => read.modified > seen.modified,
                None => true,
            };
            if newer {
                newest = Some(read);
            }
        }
    }
    let Some(read) = newest else {
        return Ok(Fetch::default());
    };
    let unknown = |why: String| Fetch {
        at: read.modified,
        named: false,
        problem: Some(why),
    };
    if read.bytes.len() as u64 > FETCH_HEAD_LIMIT {
        return Ok(unknown(format!(
            "FETCH_HEAD is longer than {FETCH_HEAD_LIMIT} bytes"
        )));
    }
    let text = match std::str::from_utf8(&read.bytes) {
        Ok(text) => text,
        Err(error) => return Ok(unknown(format!("FETCH_HEAD is not text: {error}"))),
    };
    let url = match repo.find_remote(remote) {
        Ok(found) => match found.url() {
            Ok(url) => url.to_string(),
            Err(error) => {
                return Ok(unknown(format!(
                    "the address of remote '{remote}' cannot be read as text: {}",
                    error.message()
                )))
            }
        },
        Err(error) => {
            return Ok(unknown(format!(
                "remote '{remote}' cannot be read: {}",
                error.message()
            )))
        }
    };
    Ok(match judge_rows(text, &url, branch, commit) {
        Ok(named) => Fetch {
            at: read.modified,
            named,
            problem: None,
        },
        Err(why) => unknown(why),
    })
}

/// Whether a `FETCH_HEAD` text names `branch` of the remote at `url` at
/// `commit`. Each line is `<commit> TAB [not-for-merge] TAB <what> of <url>`
/// or `<commit> TAB [not-for-merge] TAB <url>`, as git writes it. A row
/// counts only when its address is the remote's and its branch is `branch`.
///
/// # Errors
///
/// Returns why the text does not tell: a line of another shape, rows of
/// more than one remote (an appended fetch), or the branch named twice.
fn judge_rows(text: &str, url: &str, branch: &str, commit: &str) -> Result<bool, String> {
    let wanted_url = normalized_url(url);
    let wanted_kind = format!("branch '{branch}'");
    let mut urls = BTreeSet::new();
    let mut rows = Vec::new();
    for line in text.split('\n').filter(|line| !line.is_empty()) {
        let mut fields = line.splitn(3, '\t');
        let (Some(sha), Some(_), Some(what)) = (fields.next(), fields.next(), fields.next()) else {
            return Err("FETCH_HEAD has a line of another shape".to_string());
        };
        let (kind, row_url) = match what.split_once(" of ") {
            Some((kind, row_url)) => (Some(kind), row_url),
            None => (None, what),
        };
        let row_url = normalized_url(row_url);
        if kind == Some(wanted_kind.as_str()) && row_url == wanted_url {
            rows.push(sha);
        }
        urls.insert(row_url);
    }
    if urls.len() > 1 {
        return Err(
            "FETCH_HEAD holds rows of more than one remote, so its time is not the time of this branch's fetch"
                .to_string(),
        );
    }
    if rows.len() > 1 {
        return Err(format!("FETCH_HEAD names {wanted_kind} more than once"));
    }
    Ok(rows.first() == Some(&commit))
}

/// A remote address as git writes it into `FETCH_HEAD`: without user
/// information, trailing slashes or a trailing `.git`.
fn normalized_url(url: &str) -> String {
    let mut text = match url.split_once("://") {
        Some((scheme, rest)) => {
            let host_end = rest.find('/').unwrap_or(rest.len());
            match rest[..host_end].rfind('@') {
                Some(at) => format!("{scheme}://{}", &rest[at + 1..]),
                None => url.to_string(),
            }
        }
        None => match (url.find('@'), url.find(':')) {
            (Some(at), Some(colon)) if at < colon && !url[..at].contains('/') => {
                url[at + 1..].to_string()
            }
            _ => url.to_string(),
        },
    };
    while let Some(shorter) = text.strip_suffix('/') {
        text = shorter.to_string();
    }
    if let Some(shorter) = text.strip_suffix(".git") {
        text = shorter.to_string();
    }
    text
}

/// One entry of [`GitFiles`]: a folder, and its size and time of change.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    folder: bool,
    len: u64,
    modified: Option<std::time::SystemTime>,
}

/// The git files a read-only answer must leave as they are, taken before
/// and after it (TSK-1796): the whole git folder of a linked worktree (its
/// `HEAD`, index and reflogs), and in the common git folder `config`, and
/// `HEAD` and `index` when the worktree is the main one, and the reflog
/// folder. Other files of the common folder are left out, because other
/// sessions of the same clone may write them at the same moment.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct GitFiles {
    own: Option<std::path::PathBuf>,
    common: std::path::PathBuf,
    entries: std::collections::BTreeMap<std::path::PathBuf, Entry>,
}

/// Take [`GitFiles`] of `repo`.
///
/// # Errors
///
/// Returns why a file or folder cannot be read.
pub fn git_files(repo: &Repository) -> Result<GitFiles, String> {
    let common = repo.commondir().to_path_buf();
    let own = (repo.path() != repo.commondir()).then(|| repo.path().to_path_buf());
    let mut files = GitFiles {
        own: own.clone(),
        common: common.clone(),
        entries: std::collections::BTreeMap::new(),
    };
    if let Some(own) = &own {
        walk(own, &mut files.entries)?;
    }
    let mut single = vec![common.join("config")];
    if own.is_none() {
        single.push(common.join("HEAD"));
        single.push(common.join("index"));
    }
    for path in single {
        if let Some(metadata) = crate::absence::symlink_metadata_optional(&path)
            .map_err(|error| format!("{} cannot be read: {error}", path.display()))?
        {
            files.entries.insert(path, entry(&metadata));
        }
    }
    let logs = common.join("logs");
    if crate::absence::symlink_metadata_optional(&logs)
        .map_err(|error| format!("{} cannot be read: {error}", logs.display()))?
        .is_some()
    {
        walk(&logs, &mut files.entries)?;
    }
    Ok(files)
}

fn entry(metadata: &std::fs::Metadata) -> Entry {
    Entry {
        folder: metadata.file_type().is_dir(),
        len: metadata.len(),
        modified: metadata.modified().ok(),
    }
}

/// Every file and folder under `dir`, links not followed.
fn walk(
    dir: &Path,
    out: &mut std::collections::BTreeMap<std::path::PathBuf, Entry>,
) -> Result<(), String> {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(path) = stack.pop() {
        let metadata = std::fs::symlink_metadata(&path)
            .map_err(|error| format!("{} cannot be read: {error}", path.display()))?;
        let found = entry(&metadata);
        if found.folder {
            let entries = std::fs::read_dir(&path)
                .map_err(|error| format!("{} cannot be read: {error}", path.display()))?;
            for child in entries {
                let child =
                    child.map_err(|error| format!("{} cannot be read: {error}", path.display()))?;
                stack.push(child.path());
            }
        }
        out.insert(path, found);
    }
    Ok(())
}

impl GitFiles {
    /// The paths this answer changed between `self` (before) and `after`.
    /// The worktree's own git folder and the single common files count
    /// whole. In the common reflog folder only the reflogs of `refs` count,
    /// and a folder above one of them only when it appears or goes, since
    /// other sessions change those folders when they make branches.
    #[must_use]
    pub fn changed(&self, after: &GitFiles, refs: &[String]) -> Vec<std::path::PathBuf> {
        let logs = self.common.join("logs");
        let reflogs: Vec<_> = refs.iter().map(|reference| logs.join(reference)).collect();
        let mut changed = Vec::new();
        let paths: BTreeSet<_> = self.entries.keys().chain(after.entries.keys()).collect();
        for path in paths {
            let (old, new) = (self.entries.get(path), after.entries.get(path));
            if old == new {
                continue;
            }
            let in_own = self.own.as_ref().is_some_and(|own| path.starts_with(own));
            let above_a_reflog = reflogs.iter().any(|reflog| reflog.starts_with(path))
                && old.is_some() != new.is_some();
            let counts = in_own
                || !path.starts_with(&logs)
                || reflogs.iter().any(|reflog| reflog == path)
                || above_a_reflog;
            if counts {
                changed.push(path.clone());
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_reflog_of_a_read_ref_is_a_change_and_another_branch_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(dir.path()).unwrap();
        let before = git_files(&repo).unwrap();
        let logs = dir.path().join(".git/logs/refs/heads");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(logs.join("other"), "x").unwrap();
        let after = git_files(&repo).unwrap();
        assert!(before
            .changed(&after, &["refs/heads/main".to_string()])
            .is_empty());
        std::fs::write(logs.join("main"), "x").unwrap();
        let after = git_files(&repo).unwrap();
        let changed = before.changed(&after, &["refs/heads/main".to_string()]);
        assert!(changed.contains(&logs.join("main")), "{changed:?}");
    }

    const ORIGIN: &str = "/srv/origin.git";

    #[test]
    fn a_row_counts_only_with_the_remote_address_branch_and_commit() {
        let one = "abc\t\tbranch 'main' of /srv/origin\n";
        assert_eq!(judge_rows(one, ORIGIN, "main", "abc"), Ok(true));
        assert_eq!(judge_rows(one, ORIGIN, "main", "def"), Ok(false));
        assert_eq!(judge_rows(one, ORIGIN, "mai", "abc"), Ok(false));
        let elsewhere = "abc\t\tbranch 'main' of /srv/other\n";
        assert_eq!(judge_rows(elsewhere, ORIGIN, "main", "abc"), Ok(false));
    }

    #[test]
    fn two_remotes_or_the_branch_twice_leave_the_age_unknown() {
        let appended = "abc\t\tbranch 'main' of /srv/origin\nabc\t\tbranch 'main' of /srv/other\n";
        assert!(judge_rows(appended, ORIGIN, "main", "abc").is_err());
        let twice = "abc\t\tbranch 'main' of /srv/origin\ndef\t\tbranch 'main' of /srv/origin\n";
        assert!(judge_rows(twice, ORIGIN, "main", "abc").is_err());
        assert!(judge_rows("abc only\n", ORIGIN, "main", "abc").is_err());
    }

    #[test]
    fn addresses_compare_as_git_writes_them() {
        assert_eq!(normalized_url("https://u:p@host/x.git/"), "https://host/x");
        assert_eq!(normalized_url("git@host:x.git"), "host:x");
        assert_eq!(normalized_url("/srv/origin.git"), "/srv/origin");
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

    #[cfg(unix)]
    #[test]
    fn a_fifo_is_refused_without_blocking() {
        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("FETCH_HEAD");
        let made = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap();
        assert!(made.success());
        assert!(read_regular(&fifo, Part::Head(16)).is_err());
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(dir.path().join("target"), &link).unwrap();
        std::fs::write(dir.path().join("target"), "x").unwrap();
        assert!(read_regular(&link, Part::Head(16)).is_err());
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
            ..copy.clone()
        };
        assert_eq!(unnamed.age(100), (Some(90), Some("reflog")));
        let unclear = HeldCopy {
            age_problem: Some("two remotes".into()),
            ..copy
        };
        assert_eq!(unclear.age(100), (None, None));
        assert_eq!(HeldCopy::default().age(100), (None, None));
    }
}
