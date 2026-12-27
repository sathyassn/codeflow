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
    let updated_at = match repo.reflog(&reference) {
        Ok(log) => log
            .get(0)
            .map(|entry| entry.committer().when().seconds())
            .and_then(|seconds| u64::try_from(seconds).ok()),
        Err(error) => {
            return Err(format!(
                "the reflog of {reference} cannot be read: {}",
                error.message()
            ))
        }
    };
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
