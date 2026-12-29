//! Check that a landing carried the contents of the reviewed change.

use std::collections::BTreeMap;

use git2::{FileMode, Oid, Repository};

use super::history;

/// Compare the exact file changes from the review's base to its head with
/// the changes brought by this landing. Additional paths may have landed
/// together, but any path the review changed must match in bytes and mode.
/// This covers an unchanged reviewed patch under a new commit id.
///
/// # Errors
/// A commit or tree is unreadable, or the supplied review base is outside
/// the reviewed history.
pub fn carries_reviewed_patch(
    repo: &Repository,
    review_base: Oid,
    review_head: Oid,
    landing: Oid,
) -> Result<bool, git2::Error> {
    matches_reviewed_patch(repo, review_base, review_head, landing, false)
}

/// Compare the exact file changes from the review's base to its head with
/// the changes brought by this landing, requiring the landing to touch no
/// other paths. Every path the review changed must match in bytes and mode,
/// and no extra added, modified, or deleted path may appear on the landing.
///
/// # Errors
/// A commit or tree is unreadable, or the supplied review base is outside
/// the reviewed history.
pub fn carries_exact_reviewed_patch(
    repo: &Repository,
    review_base: Oid,
    review_head: Oid,
    landing: Oid,
) -> Result<bool, git2::Error> {
    matches_reviewed_patch(repo, review_base, review_head, landing, true)
}

fn matches_reviewed_patch(
    repo: &Repository,
    review_base: Oid,
    review_head: Oid,
    landing: Oid,
    exact: bool,
) -> Result<bool, git2::Error> {
    let _judgment = history::judgment();
    if review_base == review_head {
        return Ok(false);
    }
    if !history::descendant_of(repo, review_head, review_base)? {
        return Err(git2::Error::from_str(
            "review base is not an ancestor of the review head",
        ));
    }
    let landed = repo.find_commit(landing)?;
    let parent = history::parent(repo, &landed, 0)?;
    let diff = |before: Oid, after: Oid| {
        let before = repo.find_commit(before)?.tree()?;
        let after = repo.find_commit(after)?.tree()?;
        repo.diff_tree_to_tree(Some(&before), Some(&after), None)
    };
    let reviewed = diff(review_base, review_head)?;
    let landed = diff(parent.id(), landing)?;
    let observed: BTreeMap<_, _> = landed.deltas().map(|delta| file_change(&delta)).collect();
    if exact && observed.len() != reviewed.deltas().len() {
        return Ok(false);
    }
    Ok(reviewed.deltas().len() > 0
        && reviewed
            .deltas()
            .map(|delta| file_change(&delta))
            .all(|(paths, files)| observed.get(&paths) == Some(&files)))
}

type Paths<'a> = (Option<&'a [u8]>, Option<&'a [u8]>);
type FileChange = (Oid, FileMode, Oid, FileMode);

fn file_change<'a>(delta: &git2::DiffDelta<'a>) -> (Paths<'a>, FileChange) {
    let old = delta.old_file();
    let new = delta.new_file();
    (
        (old.path_bytes(), new.path_bytes()),
        (old.id(), old.mode(), new.id(), new.mode()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_squash_can_carry_the_exact_reviewed_delta_with_other_paths() {
        let dir = tempfile::tempdir().unwrap();
        let (repo, base) = crate::git::repo_with_tree(dir.path(), &[(b"file", b"old")]);
        let commit = |files: &[(&str, &[u8])], message: &str| {
            let base = repo.find_commit(base).unwrap();
            let tree = base.tree().unwrap();
            let mut builder = repo.treebuilder(Some(&tree)).unwrap();
            for &(path, bytes) in files {
                builder
                    .insert(path, repo.blob(bytes).unwrap(), 0o100_644)
                    .unwrap();
            }
            let tree = repo.find_tree(builder.write().unwrap()).unwrap();
            let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
            repo.commit(None, &signature, &signature, message, &tree, &[&base])
                .unwrap()
        };
        let reviewed = commit(&[("file", b"reviewed")], "reviewed");
        let squash = commit(&[("file", b"reviewed"), ("extra", b"other")], "squash");
        assert_ne!(reviewed, squash);
        assert!(carries_reviewed_patch(&repo, base, reviewed, squash).unwrap());

        let edited = commit(&[("file", b" reviewed")], "edited");
        assert!(!carries_reviewed_patch(&repo, base, reviewed, edited).unwrap());
        assert!(!carries_reviewed_patch(&repo, base, base, squash).unwrap());
        assert!(carries_reviewed_patch(&repo, squash, reviewed, edited).is_err());
    }

    #[test]
    fn exact_reviewed_patch_rejects_extra_added_modified_or_deleted_files() {
        let dir = tempfile::tempdir().unwrap();
        let (repo, base) =
            crate::git::repo_with_tree(dir.path(), &[(b"file", b"old"), (b"keep", b"same")]);
        let commit = |parents: &[Oid], files: &[(&str, &[u8])], remove: &[&str], msg: &str| {
            let parent_commits: Vec<_> = parents
                .iter()
                .map(|oid| repo.find_commit(*oid).unwrap())
                .collect();
            let tree = parent_commits[0].tree().unwrap();
            let mut builder = repo.treebuilder(Some(&tree)).unwrap();
            for &(path, bytes) in files {
                builder
                    .insert(path, repo.blob(bytes).unwrap(), 0o100_644)
                    .unwrap();
            }
            for &path in remove {
                builder.remove(path).unwrap();
            }
            let tree = repo.find_tree(builder.write().unwrap()).unwrap();
            let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
            let refs: Vec<&_> = parent_commits.iter().collect();
            repo.commit(None, &signature, &signature, msg, &tree, &refs)
                .unwrap()
        };
        let reviewed = commit(&[base], &[("file", b"reviewed")], &[], "reviewed");

        let exact_squash = commit(&[base], &[("file", b"reviewed")], &[], "exact squash");
        assert_ne!(reviewed, exact_squash);
        assert!(carries_exact_reviewed_patch(&repo, base, reviewed, exact_squash).unwrap());

        let exact_merge = commit(&[base, reviewed], &[("file", b"reviewed")], &[], "merge");
        assert!(carries_exact_reviewed_patch(&repo, base, reviewed, exact_merge).unwrap());

        let extra_add = commit(
            &[base],
            &[("file", b"reviewed"), ("extra", b"new")],
            &[],
            "add",
        );
        assert!(!carries_exact_reviewed_patch(&repo, base, reviewed, extra_add).unwrap());

        let extra_modify = commit(
            &[base],
            &[("file", b"reviewed"), ("keep", b"new")],
            &[],
            "mod",
        );
        assert!(!carries_exact_reviewed_patch(&repo, base, reviewed, extra_modify).unwrap());

        let extra_delete = commit(&[base], &[("file", b"reviewed")], &["keep"], "delete");
        assert!(!carries_exact_reviewed_patch(&repo, base, reviewed, extra_delete).unwrap());

        let tampered_merge = commit(
            &[base, reviewed],
            &[("file", b"reviewed"), ("extra", b"new")],
            &[],
            "tampered merge",
        );
        assert!(!carries_exact_reviewed_patch(&repo, base, reviewed, tampered_merge).unwrap());
    }
}
