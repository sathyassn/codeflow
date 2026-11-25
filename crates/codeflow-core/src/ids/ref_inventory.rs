//! Read code-ref records with one blob batch and in-process tree listings.

use std::collections::{HashMap, HashSet};

use super::entry::{frontmatter_value, record_id_from_path, RECORD_ROOTS};
use super::git::Git;
use super::inventory::{Copy, RefRecords};
use super::IdsError;

/// Resolve range paths without reading their contents. Different paths may
/// name the same blob, and its bytes must only enter the batch once.
pub(super) fn blob_ids(git: &Git, specs: &[String]) -> Result<Vec<String>, IdsError> {
    if specs.is_empty() {
        return Ok(Vec::new());
    }
    let request = format!("{}\n", specs.join("\n"));
    let headers = git.run_input(&["cat-file", "--batch-check"], request.as_bytes())?;
    let mut headers: Vec<_> = headers.split('\n').collect();
    // Discard only the final LF framing field; preserve CR and empty rows.
    if headers.last() == Some(&"") {
        let _ = headers.pop();
    }
    if headers.len() != specs.len() {
        return Err(IdsError::Git(format!(
            "git cat-file: answer count mismatch (returned {}; requested {})",
            headers.len(),
            specs.len()
        )));
    }
    specs
        .iter()
        .zip(headers)
        .map(|(spec, header)| {
            if header.ends_with(" missing") {
                return Err(IdsError::Git(format!(
                    "git cat-file: requested blob {spec} is missing; repair the repository objects, then retry"
                )));
            }
            let fields: Vec<_> = header.split(' ').collect();
            let [oid, _kind, size] = fields.as_slice() else {
                return Err(IdsError::Git(format!("git cat-file: bad header {header}")));
            };
            if !matches!(oid.len(), 40 | 64)
                || !oid.bytes().all(|byte| byte.is_ascii_hexdigit())
                || size.parse::<usize>().is_err()
            {
                return Err(IdsError::Git(format!("git cat-file: bad header {header}")));
            }
            Ok((*oid).to_string())
        })
        .collect()
}

/// The record blobs one invocation has read, by blob id. The caller holds it
/// and passes it to every judgment it runs, so no record blob is read twice.
#[derive(Debug, Default)]
pub(super) struct RecordBlobs {
    texts: HashMap<String, Vec<u8>>,
}

impl RecordBlobs {
    /// Read the blobs of `ids` not read yet, in order, in one batch.
    pub(super) fn fetch<'a>(
        &mut self,
        git: &Git,
        ids: impl Iterator<Item = &'a str>,
    ) -> Result<(), IdsError> {
        let mut asked = HashSet::new();
        let unread: Vec<String> = ids
            .filter(|id| !self.texts.contains_key(*id) && asked.insert(*id))
            .map(str::to_string)
            .collect();
        self.texts.extend(git.blobs(&unread)?);
        Ok(())
    }

    /// The bytes of a blob that [`RecordBlobs::fetch`] has read.
    pub(super) fn bytes(&self, id: &str) -> &[u8] {
        &self.texts[id]
    }
}

/// Keep ref order and Git's recursive tree order while sharing object reads.
/// `blobs` includes what this invocation has already read.
pub(super) fn read(
    git: &Git,
    refs: Vec<(String, String)>,
    blobs: &mut RecordBlobs,
) -> Result<Vec<RefRecords>, IdsError> {
    if refs.is_empty() {
        return Ok(Vec::new());
    }
    let repo = git2::Repository::open(git.root()).map_err(|error| tree_error(&error))?;
    let mut trees = HashMap::new();
    let mut distinct = Vec::new();
    for (_, sha) in &refs {
        if !trees.contains_key(sha) {
            trees.insert(sha.clone(), list(&repo, sha)?);
            distinct.push(sha);
        }
    }
    let copies = distinct.into_iter().flat_map(|sha| &trees[sha]);
    blobs.fetch(git, copies.map(|copy| copy.blob.as_str()))?;

    let mut uids = HashMap::new();
    let mut out = Vec::new();
    for (refname, sha) in refs {
        let mut copies = trees[&sha].clone();
        for copy in &mut copies {
            if !uids.contains_key(&copy.blob) {
                let text = std::str::from_utf8(blobs.bytes(&copy.blob)).map_err(|error| {
                    IdsError::Git(format!("record {} is not valid UTF-8: {error}", copy.path))
                })?;
                uids.insert(copy.blob.clone(), frontmatter_value(text, "uid"));
            }
            copy.uid = uids[&copy.blob].clone();
        }
        out.push(RefRecords {
            refname,
            sha,
            copies,
        });
    }
    Ok(out)
}

fn list(repo: &git2::Repository, sha: &str) -> Result<Vec<Copy>, IdsError> {
    list_paths(repo, sha, &RECORD_ROOTS)
}

/// List provenance paths without starting a child for each history or tip.
pub(super) fn list_at(git: &Git, sha: &str, paths: &[&str]) -> Result<Vec<Copy>, IdsError> {
    let repo = git2::Repository::open(git.root()).map_err(|error| tree_error(&error))?;
    list_paths(&repo, sha, paths)
}

fn list_paths(repo: &git2::Repository, sha: &str, paths: &[&str]) -> Result<Vec<Copy>, IdsError> {
    let tree = revision(repo, sha)
        .and_then(|object| object.peel_to_tree())
        .map_err(|error| tree_error(&error))?;
    let mut copies = Vec::new();
    let paths: Vec<_> = paths
        .iter()
        .map(|path| crate::git::GitName::from_storage_key(path))
        .collect();
    crate::git::walk_tree(repo, &tree, &mut |name, entry| {
        let path = name.bytes();
        // Skip unrelated subtrees, including any that cannot be read. Only
        // the requested roots or record paths belong to this scan.
        let inside = paths.iter().any(|root| {
            path == root.bytes()
                || path
                    .strip_prefix(root.bytes())
                    .is_some_and(|rest| rest.starts_with(b"/"))
        });
        let ancestor = paths.iter().any(|root| {
            root.bytes()
                .strip_prefix(path)
                .is_some_and(|rest| rest.starts_with(b"/"))
        });
        if !inside && !ancestor {
            return crate::git::Walk::SkipTree;
        }
        if entry.kind() != Some(git2::ObjectType::Tree) && inside {
            let path = name.storage_key();
            if let Some(id) = record_id_from_path(&path) {
                copies.push(Copy {
                    id,
                    path,
                    blob: entry.id().to_string(),
                    uid: None,
                });
            }
        }
        crate::git::Walk::Continue
    })
    .map_err(|error| tree_error(&error))?;
    Ok(copies)
}

/// Bind a full-length id to that exact object, as `git ls-tree` does: a
/// missing object refuses and never falls back to a ref of the same name.
/// Any other revision (an abbreviated id or a ref name) goes through
/// `revparse_single`.
fn revision<'r>(repo: &'r git2::Repository, sha: &str) -> Result<git2::Object<'r>, git2::Error> {
    if sha.len() == 40 && sha.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        repo.find_object(git2::Oid::from_str(sha)?, None)
    } else {
        repo.revparse_single(sha)
    }
}

fn tree_error(error: &git2::Error) -> IdsError {
    IdsError::Git(format!("cannot list code-ref records: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn treeish_tip_matches_the_legacy_reader(annotated: bool) {
        let (dir, repo, commit) = super::super::r22_fixture::repository(
            super::super::r22_fixture::TASK,
            super::super::r22_fixture::TEXT,
        );
        let object = repo.find_object(commit, None).unwrap();
        let signature = git2::Signature::now("Test", "test@example.test").unwrap();
        let tip = if annotated {
            repo.tag("annotated", &object, &signature, "tag", false)
                .unwrap()
        } else {
            object.peel_to_tree().unwrap().id()
        };
        let git = Git::new(dir.path());
        let sha = tip.to_string();
        repo.reference("refs/heads/treeish", tip, true, "fixture")
            .unwrap();
        let expected = super::super::inventory::copies_at(&git, &sha).unwrap();
        assert_eq!(expected.len(), 1);
        let actual = read(
            &git,
            vec![("refs/heads/treeish".into(), sha)],
            &mut RecordBlobs::default(),
        )
        .unwrap();
        assert_eq!(actual[0].copies, expected);
    }

    #[test]
    fn annotated_tag_tip_matches_the_legacy_reader() {
        treeish_tip_matches_the_legacy_reader(true);
    }

    #[test]
    fn tree_tip_matches_the_legacy_reader() {
        treeish_tip_matches_the_legacy_reader(false);
    }

    #[test]
    fn newline_in_range_path_reports_answer_count() {
        let path = "project-management/epics/line\nbreak/tasks/TSK-001.md";
        let (dir, _repo, sha) = super::super::r22_fixture::repository(path.as_bytes(), b"record");
        let error = blob_ids(&Git::new(dir.path()), &[format!("{sha}:{path}")]).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("answer count mismatch (returned 2; requested 1)"),
            "{error}"
        );
    }

    #[test]
    fn listings_keep_git_order_and_exact_path_names() {
        let (dir, repo, _) = super::super::r22_fixture::repository(b"README.md", b"base");
        let sha = crate::git::add_commit(
            &repo,
            &[
                (b"docs/decisions/ADR-001.md", b"first"),
                (
                    b"project-management/epics/EPC-001/tasks/TSK-001.md",
                    b"nested",
                ),
                (b"project-management/tasks/TSK-002.md", b"second"),
                (
                    b"project-management/odd\xff/TSK-003.md",
                    b"invalid directory",
                ),
                (b"unrelated/tasks/TSK-004.md", b"outside"),
            ],
        );
        for paths in [
            RECORD_ROOTS.as_slice(),
            &["project-management/tasks/TSK-002.md"],
            &[
                "project-management/epics/EPC-001/tasks/TSK-001.md",
                "docs/decisions/ADR-001.md",
            ],
            &["project-management/tasks/TSK-999.md"],
        ] {
            let git = Git::new(dir.path());
            let expected: Vec<_> = git
                .tree(&sha.to_string(), paths)
                .unwrap()
                .into_iter()
                .filter(|(_, _, path)| record_id_from_path(path).is_some())
                .map(|(_, blob, path)| (blob, path))
                .collect();
            let actual: Vec<_> = list_at(&git, &sha.to_string(), paths)
                .unwrap()
                .into_iter()
                .map(|copy| (copy.blob, copy.path))
                .collect();
            assert_eq!(actual, expected, "{paths:?}");
        }
    }
}
