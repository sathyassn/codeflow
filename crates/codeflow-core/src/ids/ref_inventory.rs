//! Read code-ref records with a fixed number of Git children.
//!
//! Trees and blobs come from the one `cat-file --batch` child of a [`Git`],
//! so this reader sees the repository and the objects that Git sees. It reads
//! one tip at a time, when the caller asks for it. Where that child gives no
//! whole answer for a tip or for the range's records, they are read again with
//! commands of their own, which read every tip before TSK-1517, and a refusal
//! of theirs stands. It therefore keeps Git's text and its place in the order.
//! Such a retry can add Git children and read an object again. The fixed
//! number of children therefore does not hold for a tip that those commands
//! can read and the one child cannot; no object store is known to have one.
//! A record that is not a blob is refused on either way of reading it.

use std::collections::HashMap;
use std::rc::Rc;
use std::str::Utf8Error;

use super::entry::{frontmatter_value, record_id_from_path, RECORD_ROOTS};
use super::git::{is_full_id, Git, Object};
use super::inventory::{copies_and_objects, Copy};
use super::IdsError;
use crate::git::GitName;

/// Resolve range paths without reading their contents. Different paths may
/// name the same blob, and its bytes must only be read once.
fn blob_ids(git: &Git, specs: &[String]) -> Result<Vec<String>, IdsError> {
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
    headers
        .into_iter()
        .map(|header| {
            let fields: Vec<_> = header.split(' ').collect();
            match fields.as_slice() {
                [oid, _kind, _size] if is_full_id(oid) => Ok((*oid).to_string()),
                _ => Err(IdsError::Git(format!("git cat-file: bad header {header}"))),
            }
        })
        .collect()
}

/// The `uid` of a record's text, or why the bytes are not text.
type Uid = Result<Option<String>, Utf8Error>;

fn uid_of(bytes: &[u8]) -> Uid {
    std::str::from_utf8(bytes).map(|text| frontmatter_value(text, "uid"))
}

/// Why the one child did not give a record blob.
enum Unread {
    /// It gave no whole answer.
    NoAnswer,
    /// The object is not a blob.
    Kind(IdsError),
}

fn require_blob(object: &Object) -> Result<(), IdsError> {
    if object.kind == "blob" {
        return Ok(());
    }
    Err(IdsError::Git(format!(
        "git cat-file: requested blob {} is a {}; repair the repository objects, then retry",
        object.id, object.kind
    )))
}

/// The record blobs one invocation has read, by blob id. The caller holds it
/// and passes it to every judgment it runs, so only a retry reads a record
/// blob twice.
#[derive(Debug, Default)]
pub(super) struct RecordBlobs {
    uids: HashMap<String, Uid>,
}

impl RecordBlobs {
    /// Read the blob `id` unless it is already read. Only a blob that was
    /// read in full is kept.
    fn fetch(&mut self, git: &Git, id: &str) -> Result<(), Unread> {
        if self.uids.contains_key(id) {
            return Ok(());
        }
        let object = git.object(id).ok_or(Unread::NoAnswer)?;
        require_blob(&object).map_err(Unread::Kind)?;
        self.uids.insert(id.to_string(), uid_of(&object.bytes));
        Ok(())
    }

    /// The `uid` in a blob that [`RecordBlobs::fetch`] has read.
    fn uid(&self, id: &str) -> Uid {
        self.uids[id].clone()
    }

    /// The `uid` of the record each `rev:path` of `specs` names.
    ///
    /// # Errors
    ///
    /// Returns an error when git fails, a spec names no blob or a record is
    /// not text.
    pub(super) fn range_uids(
        &mut self,
        git: &Git,
        specs: Vec<String>,
    ) -> Result<HashMap<String, Option<String>>, IdsError> {
        let ids = blob_ids(git, &specs).map_err(|_| Unread::NoAnswer);
        let read = ids.and_then(|ids| {
            ids.iter().try_for_each(|id| self.fetch(git, id))?;
            Ok(ids)
        });
        match read {
            Ok(ids) => texts(specs, ids.iter().map(|id| self.uid(id)).collect()),
            Err(why) => {
                let objects = git.batch(&specs)?;
                let uids = specs.iter().map(|spec| uid_of(&objects[spec].bytes));
                let texts = texts(specs.clone(), uids.collect())?;
                if let Unread::Kind(error) = why {
                    return Err(error);
                }
                for spec in &specs {
                    require_blob(&objects[spec])?;
                }
                Ok(texts)
            }
        }
    }
}

/// `uids` by the spec at the same place, or the refusal of the first record
/// that is not text.
fn texts(specs: Vec<String>, uids: Vec<Uid>) -> Result<HashMap<String, Option<String>>, IdsError> {
    specs
        .into_iter()
        .zip(uids)
        .map(|(spec, uid)| match uid {
            Ok(uid) => Ok((spec, uid)),
            Err(error) => Err(not_text(&spec, &error)),
        })
        .collect()
}

fn not_text(record: &str, error: &Utf8Error) -> IdsError {
    IdsError::Git(format!("record {record} is not valid UTF-8: {error}"))
}

/// The trees one listing has read, by tree id.
type Trees = HashMap<String, Rc<[u8]>>;

/// Reads the record copies of code-ref tips, each distinct tip once and each
/// blob once, in the order the caller asks for them.
pub(super) struct Tips<'a> {
    git: &'a Git,
    blobs: &'a mut RecordBlobs,
    trees: Trees,
    read: HashMap<String, Vec<Copy>>,
}

impl<'a> Tips<'a> {
    /// `blobs` includes what this invocation has already read.
    pub(super) fn new(git: &'a Git, blobs: &'a mut RecordBlobs) -> Tips<'a> {
        Tips {
            git,
            blobs,
            trees: Trees::new(),
            read: HashMap::new(),
        }
    }

    /// The record copies in the tip `sha`, in Git's recursive tree order.
    ///
    /// # Errors
    ///
    /// Returns the error that [`super::inventory::copies_at`] gives for this
    /// tip, or an error for a record that is not a blob.
    pub(super) fn copies(&mut self, sha: &str) -> Result<Vec<Copy>, IdsError> {
        if let Some(copies) = self.read.get(sha) {
            return Ok(copies.clone());
        }
        let copies = match self.listed(sha) {
            Ok(mut copies) => {
                for copy in &mut copies {
                    copy.uid = self
                        .blobs
                        .uid(&copy.blob)
                        .map_err(|error| not_text(&copy.path, &error))?;
                }
                copies
            }
            Err(why) => {
                let (copies, objects) = copies_and_objects(self.git, sha)?;
                if let Unread::Kind(error) = why {
                    return Err(error);
                }
                for copy in &copies {
                    require_blob(&objects[&copy.blob])?;
                }
                copies
            }
        };
        self.read.insert(sha.to_string(), copies.clone());
        Ok(copies)
    }

    /// The copies in `sha`, with every blob of theirs read and no `uid` yet.
    fn listed(&mut self, sha: &str) -> Result<Vec<Copy>, Unread> {
        let copies = list(self.git, sha, &RECORD_ROOTS, &mut self.trees).ok_or(Unread::NoAnswer)?;
        for copy in &copies {
            self.blobs.fetch(self.git, &copy.blob)?;
        }
        Ok(copies)
    }
}

/// The record copies in `rev` at or under `paths`, with no `uid`, listed
/// without starting a child for each revision.
///
/// # Errors
///
/// Returns an error when git fails.
pub(super) fn list_at(git: &Git, rev: &str, paths: &[&str]) -> Result<Vec<Copy>, IdsError> {
    if let Some(copies) = list(git, rev, paths, &mut Trees::new()) {
        return Ok(copies);
    }
    Ok(git
        .tree(rev, paths)?
        .into_iter()
        .filter_map(|(_, blob, path)| copy_at(path, blob))
        .collect())
}

fn copy_at(path: String, blob: String) -> Option<Copy> {
    record_id_from_path(&path).map(|id| Copy {
        id,
        path,
        blob,
        uid: None,
    })
}

/// List through the one child. `None` means that it could not answer for the
/// whole listing. Only a full id is asked for this way: `git ls-tree` resolves
/// any other name by its own rules, and no judgment lists such a name once
/// for each tip.
fn list(git: &Git, rev: &str, paths: &[&str], trees: &mut Trees) -> Option<Vec<Copy>> {
    if !is_full_id(rev) {
        return None;
    }
    let root = git.object(&format!("{rev}^{{tree}}"))?;
    if root.kind != "tree" {
        return None;
    }
    let mut listing = Listing {
        git,
        paths: paths
            .iter()
            .map(|path| GitName::from_storage_key(path))
            .collect(),
        id_bytes: root.id.len() / 2,
        trees,
        copies: Vec::new(),
    };
    listing.walk(&root.bytes, &GitName::default())?;
    Some(listing.copies)
}

struct Listing<'a> {
    git: &'a Git,
    paths: Vec<GitName>,
    id_bytes: usize,
    trees: &'a mut Trees,
    copies: Vec<Copy>,
}

impl Listing<'_> {
    /// Walk one tree object in its own order, which is Git's. `None` means
    /// that a tree object under the requested paths could not be read.
    fn walk(&mut self, tree: &[u8], prefix: &GitName) -> Option<()> {
        let mut rest = tree;
        while !rest.is_empty() {
            let (entry, after) = entry(rest, self.id_bytes)?;
            rest = after;
            let path = if prefix.is_empty() {
                GitName::from_bytes(entry.name)
            } else {
                prefix.joined(b"/").joined(entry.name)
            };
            // Skip unrelated subtrees, including any that cannot be read. Only
            // the requested roots or record paths belong to this scan.
            let inside = self.paths.iter().any(|root| holds(root, &path));
            if entry.is_tree {
                if inside || self.paths.iter().any(|root| holds(&path, root)) {
                    let subtree = self.subtree(hex(entry.id))?;
                    self.walk(&subtree, &path)?;
                }
            } else if inside {
                self.copies
                    .extend(copy_at(path.storage_key(), hex(entry.id)));
            }
        }
        Some(())
    }

    fn subtree(&mut self, id: String) -> Option<Rc<[u8]>> {
        if let Some(bytes) = self.trees.get(&id) {
            return Some(Rc::clone(bytes));
        }
        let object = self.git.object(&id)?;
        if object.kind != "tree" {
            return None;
        }
        let bytes: Rc<[u8]> = object.bytes.into();
        self.trees.insert(id, Rc::clone(&bytes));
        Some(bytes)
    }
}

/// Whether `path` is `root` or is under it.
fn holds(root: &GitName, path: &GitName) -> bool {
    path.bytes()
        .strip_prefix(root.bytes())
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(b"/"))
}

struct TreeEntry<'a> {
    is_tree: bool,
    name: &'a [u8],
    id: &'a [u8],
}

/// The first entry of a tree object's bytes (`mode SP name NUL id`), and the
/// bytes after it.
fn entry(bytes: &[u8], id_bytes: usize) -> Option<(TreeEntry<'_>, &[u8])> {
    let space = bytes.iter().position(|byte| *byte == b' ')?;
    let mode = octal(&bytes[..space])?;
    let bytes = &bytes[space + 1..];
    let end = bytes.iter().position(|byte| *byte == 0)?;
    let (name, bytes) = (&bytes[..end], &bytes[end + 1..]);
    if name.is_empty() || bytes.len() < id_bytes {
        return None;
    }
    let (id, after) = bytes.split_at(id_bytes);
    let entry = TreeEntry {
        is_tree: mode & 0o170_000 == 0o040_000,
        name,
        id,
    };
    Some((entry, after))
}

fn octal(digits: &[u8]) -> Option<u32> {
    if digits.is_empty() {
        return None;
    }
    digits.iter().try_fold(0_u32, |mode, digit| match digit {
        b'0'..=b'7' => mode.checked_mul(8)?.checked_add(u32::from(digit - b'0')),
        _ => None,
    })
}

fn hex(id: &[u8]) -> String {
    use std::fmt::Write as _;
    id.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

#[cfg(test)]
mod tests {
    use super::super::inventory::copies_at;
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
        let expected = copies_at(&git, &sha).unwrap();
        assert_eq!(expected.len(), 1);
        let mut blobs = RecordBlobs::default();
        let mut tips = Tips::new(&git, &mut blobs);
        assert_eq!(tips.copies(&sha).unwrap(), expected);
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

    /// The tips read before a failing one are whole, the failing one keeps
    /// nothing as read, and the one child goes on answering.
    #[test]
    fn a_missing_blob_keeps_only_whole_reads() {
        let (dir, repo, first) = super::super::r22_fixture::repository(
            super::super::r22_fixture::TASK,
            super::super::r22_fixture::TEXT,
        );
        let gone = b"---\nid: TSK-001\nuid: 00000000-0000-4000-8000-000000000002\n---\n";
        let second = crate::git::add_commit(&repo, &[(super::super::r22_fixture::TASK, gone)]);
        super::super::r22_fixture::remove_blob(&repo, gone);
        let git = Git::new(dir.path());
        let mut blobs = RecordBlobs::default();
        let mut tips = Tips::new(&git, &mut blobs);
        let copies = tips.copies(&first.to_string()).unwrap();
        let expected = copies_at(&git, &second.to_string()).unwrap_err();
        for _ in 0..2 {
            let error = tips.copies(&second.to_string()).unwrap_err();
            assert_eq!(error.to_string(), expected.to_string());
        }
        let first_blob = copies[0].blob.clone();
        assert_eq!(tips.read.len(), 1);
        assert_eq!(blobs.uids.keys().collect::<Vec<_>>(), [&first_blob]);
        // The whole-tip command that gave the refusal is the only other read
        // of the missing blob.
        assert!(git.object(&first_blob).is_some());
        let started = git
            .reads
            .borrow()
            .children
            .iter()
            .filter(|args| *args == "cat-file --batch")
            .count();
        assert_eq!(started, 1 + 3, "one shared child and three whole-tip reads");
    }

    /// An object of another kind under a record's name refuses, also where
    /// the old reader took its bytes.
    #[test]
    fn a_record_that_is_not_a_blob_refuses() {
        let (dir, repo, commit) = super::super::r22_fixture::repository(b"README.md", b"base");
        let mut tasks = repo.treebuilder(None).unwrap();
        tasks.insert("TSK-001.md", commit, 0o160_000).unwrap();
        let mut management = repo.treebuilder(None).unwrap();
        management
            .insert("tasks", tasks.write().unwrap(), 0o040_000)
            .unwrap();
        let mut root = repo.treebuilder(None).unwrap();
        root.insert("project-management", management.write().unwrap(), 0o040_000)
            .unwrap();
        let tree = root.write().unwrap().to_string();
        let git = Git::new(dir.path());
        assert_eq!(copies_at(&git, &tree).unwrap().len(), 1);
        let refusal = format!("requested blob {commit} is a commit");
        let mut blobs = RecordBlobs::default();
        let error = Tips::new(&git, &mut blobs).copies(&tree).unwrap_err();
        assert!(error.to_string().contains(&refusal), "{error}");
        let spec = format!("{tree}:project-management/tasks/TSK-001.md");
        let error = blobs.range_uids(&git, vec![spec]).unwrap_err();
        assert!(error.to_string().contains(&refusal), "{error}");
        assert!(blobs.uids.is_empty());
    }

    #[test]
    fn a_cut_tree_entry_is_no_answer() {
        let whole = [b"100644 a\0".as_slice(), &[7; 20]].concat();
        assert!(entry(&whole, 20).is_some());
        for end in 0..whole.len() {
            assert!(entry(&whole[..end], 20).is_none(), "{end}");
        }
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
            let actual: Vec<_> = list(&git, &sha.to_string(), paths, &mut Trees::new())
                .unwrap()
                .into_iter()
                .map(|copy| (copy.blob, copy.path))
                .collect();
            assert_eq!(actual, expected, "{paths:?}");
        }
    }
}
