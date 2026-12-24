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

use std::collections::BTreeMap;
use std::path::Path;

use codeflow_core::changelog::{self, ChangelogPaths, Fault, Note, Texts, Weight, REPOSITORY};
use codeflow_core::hooks::{GitPolicy, PolicyLevel, Violation};
use codeflow_core::remedy::{CHANGELOG_NOTE, CI_RANGE_UNREADABLE};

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

/// Run the check for `codeflow ci` over `base..head` and record its findings
/// and whether it ran. `base` is `None` when the range did not resolve; the
/// commit row has already reported that skip.
pub(super) fn dispatch(
    root: &Path,
    git: &GitPolicy,
    base: Option<&str>,
    head: &str,
    declared: Declared,
    tagged: &mut Vec<super::TaggedViolation>,
    ran: &mut Vec<&str>,
) {
    let level = git.changelog_standard;
    if !level.is_active() {
        return;
    }
    let Some(base) = base else {
        return;
    };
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
    let before = Files::read(root, paths, merge_base.trim_end())?;
    let after = Files::read(root, paths, head)?;

    let mut faults = Vec::new();
    // What stood there before was judged when it came in. If it is no text,
    // the new side is compared with nothing and judged in full.
    let old = before.texts(paths, &mut Vec::new());
    let new = after.texts(paths, &mut faults);
    let mut notes = Vec::new();
    for (path, file) in after.notes(paths) {
        let was = before.0.get(path);
        if was.is_some_and(|was| was == file) {
            continue;
        }
        match file.text() {
            Ok(after) => notes.push(Note {
                path,
                before: was.and_then(|was| was.text().ok()),
                after,
            }),
            Err(why) => faults.push(unreadable(path, why, Weight::Advice)),
        }
    }
    let outcome = changelog::check(paths, &old, &new, &notes);
    faults.extend(outcome.faults);

    if declared.pull_request {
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

/// One entry of a commit's tree, with its content when it is a file.
#[derive(Debug, PartialEq, Eq)]
struct File {
    mode: String,
    content: Vec<u8>,
}

impl File {
    fn text(&self) -> Result<&str, &'static str> {
        match self.mode.as_str() {
            "100644" | "100755" => {
                std::str::from_utf8(&self.content).map_err(|_| "is not UTF-8 text")
            }
            "120000" => Err("is a symbolic link"),
            "160000" => Err("is a submodule"),
            _ => Err("is no regular file"),
        }
    }
}

/// The changelog files of one commit, by path.
struct Files(BTreeMap<String, File>);

impl Files {
    fn read(root: &Path, paths: &ChangelogPaths, commit: &str) -> Result<Self, String> {
        let listed = super::git_bytes(
            root,
            &[
                "ls-tree",
                "-r",
                "-z",
                "--full-tree",
                commit,
                "--",
                paths.changelog,
                paths.archive,
                paths.notes,
            ],
        )?;
        let mut found = Vec::new();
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
            let path = codeflow_core::git::GitName::from_bytes(path).storage_key();
            found.push((path, mode.to_string(), id.to_string()));
        }
        // A submodule's id is a commit of another repository.
        let ids: Vec<&str> = found
            .iter()
            .filter(|(_, mode, _)| mode != "160000")
            .map(|(_, _, id)| id.as_str())
            .collect();
        let contents = super::read_blobs(root, &ids)?;
        Ok(Self(
            found
                .into_iter()
                .map(|(path, mode, id)| {
                    let content = contents.get(&id).cloned().unwrap_or_default();
                    (path, File { mode, content })
                })
                .collect(),
        ))
    }

    /// The changelog and the archive; a file that holds no text is a fault.
    fn texts(&self, paths: &ChangelogPaths, faults: &mut Vec<Fault>) -> Texts<'_> {
        let mut text = |path: &str| match self.0.get(path)?.text() {
            Ok(text) => Some(text),
            Err(why) => {
                faults.push(unreadable(path, why, Weight::Refused));
                None
            }
        };
        Texts {
            changelog: text(paths.changelog),
            archive: text(paths.archive),
        }
    }

    fn notes<'a>(&'a self, paths: &'a ChangelogPaths) -> impl Iterator<Item = (&'a str, &'a File)> {
        self.0
            .iter()
            .map(|(path, file)| (path.as_str(), file))
            .filter(|(path, _)| {
                path.strip_prefix(paths.notes)
                    .is_some_and(|rest| rest.starts_with('/'))
                    && Path::new(path)
                        .extension()
                        .is_some_and(|extension| extension.eq_ignore_ascii_case("md"))
            })
    }
}
