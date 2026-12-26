//! The changelog row of `codeflow ci` (TSK-1773): the notes a change adds,
//! judged by the changelog standard at the level of
//! `git.changelog_standard`. `codeflow_core::changelog` judges the texts;
//! this module reads them, from the merge-base and from the head, and adds
//! the two warnings that need the whole change: a breaking change without a
//! breaking entry, and a shipped change without any entry.
//!
//! Only committed objects are read, by the two commit ids, and nothing is
//! written. So a file edited meanwhile, a second run or a stopped run cannot
//! change a verdict.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use codeflow_core::changelog::{self, ChangelogPaths, Fault, Note, Texts, Weight, REPOSITORY};
use codeflow_core::git::GitName;
use codeflow_core::hooks::{PolicyLevel, Violation};
use codeflow_core::remedy::{CHANGELOG_NOTE, CI_RANGE_UNREADABLE};

/// The most a change may add or edit in the notes folder for the check to
/// read it.
const MAX_NOTES: usize = 200;
/// 8 MiB: the most the check reads of one changelog file, and of all notes
/// together, both sides counted.
const MAX_BYTES: u64 = 8 * 1024 * 1024;

/// The policy rule, set by `git.changelog_standard`.
const RULE: &str = "git.changelog_standard";

/// What the pull request says about its effect on users.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Declared {
    /// There is a pull request body, so its author can answer a warning.
    pull_request: bool,
    /// `Breaking: yes`, or a commit marked as breaking.
    breaking: bool,
    /// `Impact: none`: no user notices the change.
    no_impact: bool,
}

impl Declared {
    pub(super) fn read(body: Option<&str>, breaking_commit: bool) -> Self {
        let (breaking, no_impact) = body.map_or((false, false), super::pr_body::effect_on_users);
        Self {
            pull_request: body.is_some(),
            breaking: breaking || breaking_commit,
            no_impact,
        }
    }
}

/// Run the check for `codeflow ci` over `base..head` at `level` and record
/// its findings. The caller skips it where the check is off.
pub(super) fn dispatch(
    root: &Path,
    level: PolicyLevel,
    base: &str,
    head: &str,
    declared: Declared,
    tagged: &mut Vec<super::TaggedViolation>,
    ran: &mut Vec<&str>,
) {
    ran.push("changelog");
    // One set of paths today. A repository whose parts have versions of
    // their own would name one set for each part.
    let findings = match judge(root, &REPOSITORY, level, base, head, declared) {
        Ok(findings) => findings,
        Err(error) => vec![Violation::new(
            RULE,
            level,
            format!("the changelog cannot be checked: {error}"),
            CI_RANGE_UNREADABLE.remedy(),
        )],
    };
    tagged.extend(
        findings
            .into_iter()
            .map(|violation| super::TaggedViolation {
                sha: None,
                violation,
            }),
    );
}

fn judge(
    root: &Path,
    paths: &ChangelogPaths,
    level: PolicyLevel,
    base: &str,
    head: &str,
    declared: Declared,
) -> Result<Vec<Violation>, String> {
    let merge_base = super::git_stdout(root, &["merge-base", base, head])?;
    let before = Tree::read(root, paths, merge_base.trim_end())?;
    let after = Tree::read(root, paths, head)?;

    // The entries of the two trees say what the change touches, before any
    // content is read. What stood there before was judged when it came in.
    let files = [paths.changelog, paths.archive];
    let touched = files.map(|path| before.at(path) != after.at(path));
    let mut changed: Vec<Changed<'_>> = after
        .0
        .iter()
        .filter(|(name, entry)| is_note(name, paths) && before.0.get(name) != Some(entry))
        .map(|(name, entry)| Changed {
            path: name.display().to_string(),
            before: before.0.get(name),
            after: entry,
        })
        .collect();
    let mut wanted: Vec<&Entry> = changed
        .iter()
        .flat_map(|note| note.before.into_iter().chain([note.after]))
        .collect();
    let sizes = sizes(root, &wanted)?;
    let total: u64 = wanted.iter().filter_map(|entry| sizes.get(&entry.id)).sum();

    let mut faults = Vec::new();
    let unread = changed.len() > MAX_NOTES || total > MAX_BYTES;
    if unread {
        faults.push(Fault {
            path: paths.notes.to_string(),
            line: None,
            weight: Weight::Advice,
            what: format!(
                "the change adds or edits {} note(s), and the check reads at most {MAX_NOTES} \
                 notes and 8 MiB together, so it read none",
                changed.len()
            ),
            form: "add the notes in smaller changes, or have a person read them".to_string(),
        });
        changed.clear();
        wanted.clear();
    }
    // The two files are read together: a new version may need the archive,
    // and a new archive the old changelog.
    if touched.contains(&true) {
        wanted.extend(files.iter().filter_map(|path| before.at(path)));
        wanted.extend(files.iter().filter_map(|path| after.at(path)));
    }
    let contents = Contents::read(root, &wanted)?;

    let failed = |tree: &Tree| -> Vec<(&str, &str)> {
        let why = |path| Some((path, contents.text(tree.at(path)?).err()?));
        files.into_iter().filter_map(why).collect()
    };
    let (mut old, mut new) = (Texts::default(), Texts::default());
    let (was_unread, is_unread) = (failed(&before), failed(&after));
    if touched.contains(&true) {
        old = contents.texts(&before, paths, &was_unread);
        new = contents.texts(&after, paths, &is_unread);
    }
    for (path, touched) in files.into_iter().zip(touched) {
        let why = is_unread.iter().find(|(file, _)| *file == path);
        if let (true, Some((_, why))) = (touched, why) {
            faults.push(unreadable(path, why, Weight::Refused));
        }
    }
    let mut notes = Vec::new();
    for note in &changed {
        match contents.text(note.after) {
            Ok(after) => notes.push(Note {
                path: &note.path,
                before: note.before.and_then(|was| contents.text(was).ok()),
                after,
            }),
            Err(why) => faults.push(unreadable(&note.path, why, Weight::Advice)),
        }
    }
    let outcome = changelog::check(paths, &old, &new, &notes);
    faults.extend(outcome.faults);

    // Whether an unread note is the missing entry, nobody knows.
    if declared.pull_request && !unread {
        let missing = |what: &str, form: &str| Fault {
            path: paths.changelog.to_string(),
            line: None,
            weight: Weight::Advice,
            what: what.to_string(),
            form: form.to_string(),
        };
        if declared.breaking && !outcome.new_breaking {
            faults.push(missing(
                "the change is declared as breaking, and no new entry says so",
                "add `- **Breaking: <what stops working>.** <What to do about it.>`, \
                 or do it in the note a release tool joins",
            ));
        } else if !outcome.new_entry && !declared.no_impact && ships(root, base, head)? {
            faults.push(missing(
                "the change touches product paths, and no new entry says what users notice",
                "add an entry, or state `Impact: none` under Release impact in the pull request body",
            ));
        }
    }
    Ok(faults.iter().map(|fault| violation(fault, level)).collect())
}

fn violation(fault: &Fault, level: PolicyLevel) -> Violation {
    let level = match fault.weight {
        Weight::Refused => level,
        Weight::Advice => level.lower(PolicyLevel::Warn),
    };
    let place = fault.line.map_or_else(
        || fault.path.clone(),
        |line| format!("{}:{line}", fault.path),
    );
    Violation::new(
        RULE,
        level,
        format!("{place}: {}", fault.what),
        CHANGELOG_NOTE.with(&[("path", &fault.path), ("form", &fault.form)]),
    )
}

/// Whether the change touches a path the project ships (`git.product_paths`
/// or the default of its stack, widened by the target's own list).
fn ships(root: &Path, base: &str, head: &str) -> Result<bool, String> {
    let project = super::change_class::project_paths(root, base)?;
    Ok(super::change_class::range_inventory(root, base, head)?
        .iter()
        .filter_map(|entry| entry.path.rule_text().ok())
        .any(|path| project.ships(path)))
}

fn unreadable(path: &str, why: &str, weight: Weight) -> Fault {
    Fault {
        path: path.to_string(),
        line: None,
        weight,
        what: format!("the file {why}, so it cannot be checked"),
        form: "make it a regular file with UTF-8 text".to_string(),
    }
}

/// A note the change adds or edits, with its path in display form.
struct Changed<'a> {
    path: String,
    before: Option<&'a Entry>,
    after: &'a Entry,
}

/// Whether the path is a Markdown file in the notes folder, by its bytes.
fn is_note(name: &GitName, paths: &ChangelogPaths) -> bool {
    let rest = name.bytes().strip_prefix(paths.notes.as_bytes());
    rest.is_some_and(|rest| {
        let ending = rest.len().saturating_sub(3);
        rest.starts_with(b"/") && rest[ending..].eq_ignore_ascii_case(b".md")
    })
}

/// One entry of a commit's tree: what Git compares, without the content.
#[derive(Debug, PartialEq, Eq)]
struct Entry {
    mode: String,
    id: String,
}

impl Entry {
    fn is_file(&self) -> bool {
        matches!(self.mode.as_str(), "100644" | "100755")
    }
}

/// The size of each file among `entries`, by object id.
fn sizes(root: &Path, entries: &[&Entry]) -> Result<BTreeMap<String, u64>, String> {
    let files = entries.iter().filter(|entry| entry.is_file());
    let ids: BTreeSet<String> = files.map(|entry| format!("{}\n", entry.id)).collect();
    if ids.is_empty() {
        return Ok(BTreeMap::new());
    }
    let input: String = ids.into_iter().collect();
    let out = super::git_with_stdin(root, &["cat-file", "--batch-check"], &input)?;
    let out = std::str::from_utf8(&out).map_err(|error| error.to_string())?;
    out.split('\n')
        .filter(|line| !line.is_empty())
        .map(|line| {
            let mut fields = line.split(' ');
            match (fields.next(), fields.next(), fields.next()) {
                (Some(id), Some("blob"), Some(size)) => size
                    .parse()
                    .map(|size| (id.to_string(), size))
                    .map_err(|error| format!("git cat-file: {line}: {error}")),
                _ => Err(format!("git cat-file: {line}")),
            }
        })
        .collect()
}

/// The content of the files the check needs, by object id. A file over
/// [`MAX_BYTES`] is not read.
struct Contents(BTreeMap<String, Vec<u8>>);

impl Contents {
    fn read(root: &Path, entries: &[&Entry]) -> Result<Self, String> {
        let sizes = sizes(root, entries)?;
        let small = sizes.iter().filter(|(_, size)| **size <= MAX_BYTES);
        let ids: Vec<&str> = small.map(|(id, _)| id.as_str()).collect();
        super::read_blobs(root, &ids).map(Self)
    }

    fn text(&self, entry: &Entry) -> Result<&str, &'static str> {
        match (entry.mode.as_str(), self.0.get(&entry.id)) {
            ("040000", _) => Err("is a folder"),
            ("120000", _) => Err("is a symbolic link"),
            ("160000", _) => Err("is a submodule"),
            (_, Some(content)) => std::str::from_utf8(content).map_err(|_| "is not UTF-8 text"),
            (_, None) => Err("is larger than 8 MiB"),
        }
    }

    /// The changelog and the archive on one side of the change.
    fn texts<'a>(
        &'a self,
        tree: &Tree,
        paths: &ChangelogPaths,
        unread: &'a [(&'a str, &'a str)],
    ) -> Texts<'a> {
        let text = |path| self.text(tree.at(path)?).ok();
        Texts {
            changelog: text(paths.changelog),
            archive: text(paths.archive),
            unread,
        }
    }
}

/// The tree entries of the changelog files of one commit, by exact path. A
/// folder has an entry of its own.
struct Tree(BTreeMap<GitName, Entry>);

impl Tree {
    fn read(root: &Path, paths: &ChangelogPaths, commit: &str) -> Result<Self, String> {
        let listed = super::git_bytes(
            root,
            &[
                "ls-tree",
                "-r",
                "-t",
                "-z",
                "--full-tree",
                commit,
                "--",
                paths.changelog,
                paths.archive,
                paths.notes,
            ],
        )?;
        let mut found = BTreeMap::new();
        for record in listed.split(|byte| *byte == 0).filter(|r| !r.is_empty()) {
            let split = record.iter().position(|byte| *byte == b'\t');
            let (meta, path) = split
                .map(|at| (&record[..at], &record[at + 1..]))
                .ok_or("git ls-tree gave a line without a path")?;
            let meta = std::str::from_utf8(meta).map_err(|error| error.to_string())?;
            let mut fields = meta.split(' ');
            let (Some(mode), Some(_), Some(id)) = (fields.next(), fields.next(), fields.next())
            else {
                return Err("git ls-tree gave a line without an object id".into());
            };
            let (mode, id) = (mode.to_string(), id.to_string());
            found.insert(GitName::from_bytes(path), Entry { mode, id });
        }
        Ok(Self(found))
    }

    fn at(&self, path: &str) -> Option<&Entry> {
        self.0.get(&GitName::from_text(path))
    }
}
