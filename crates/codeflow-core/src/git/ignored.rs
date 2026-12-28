//! Ignored files in the way of a checkout, merge, rebase or hard reset.
//!
//! Git treats an ignored file as expendable: `checkout`, `switch`, `merge`,
//! `rebase` and `reset --hard` write over it, or delete an ignored folder,
//! whenever the state they write has an entry at that place. Git holds no
//! copy, so that content is lost. A command that is about to write a known
//! set of trees first compares the ignored entries of the working tree with
//! every path those trees hold, and stops before any change when one is in
//! the way.
//!
//! An ignored entry is in the way of a written path when
//! - it has the same name (an ignored file or folder where a file goes);
//! - it lies under a written file (an ignored entry inside a folder where
//!   the new state has a file);
//! - it is an ignored file where the new state needs a folder;
//! - it is an ignored folder that holds a file or a non-folder at a place
//!   the new state writes.
//!
//! When `core.ignoreCase` is true, or the file system finds `.git` also as
//! `.GIT`, the names compare case-folded, so `Build` and `build` are the same
//! place. On macOS names also compare in Unicode NFC, as the file system does.
//! A symbolic link is an entry of its own and is never followed: an ignored
//! link where the new state has a file or needs a folder is in the way.

use std::collections::BTreeSet;
use std::path::Path;

use super::GitName;

/// Why an ignored entry is in the way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Clash {
    /// An ignored file where the new state has a file.
    FileOverFile,
    /// An ignored folder where the new state has a file.
    FolderOverFile,
    /// An ignored entry inside a folder where the new state has a file.
    InsideFile,
    /// An ignored file where the new state needs a folder.
    FileOverFolder,
    /// An ignored entry inside an ignored folder, at a place the new state
    /// writes.
    InsideFolder,
}

impl Clash {
    fn describe(self) -> &'static str {
        match self {
            Self::FileOverFile => "an ignored file where the new state has a file",
            Self::FolderOverFile => "an ignored folder where the new state has a file",
            Self::InsideFile => "inside a folder where the new state has a file",
            Self::FileOverFolder => "an ignored file where the new state needs a folder",
            Self::InsideFolder => "an ignored file at a place the new state writes",
        }
    }
}

/// One ignored entry that the planned write would overwrite or delete.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InTheWay {
    /// The ignored entry, relative to the working tree root.
    pub ignored: GitName,
    /// The path in the new state it collides with.
    pub written: GitName,
    pub clash: Clash,
}

impl InTheWay {
    /// One line naming the entry and why it is in the way.
    #[must_use]
    pub fn line(&self) -> String {
        if self.ignored == self.written {
            format!("{}: {}", self.ignored.display(), self.clash.describe())
        } else {
            format!(
                "{}: {} ('{}')",
                self.ignored.display(),
                self.clash.describe(),
                self.written.display()
            )
        }
    }
}

/// What a command will write into a working tree.
#[derive(Debug, Clone, Default)]
pub struct Planned {
    /// Commits or trees whose whole tree gets checked out or reset to.
    pub trees: Vec<String>,
    /// Revision ranges (`a..b`) whose commits get replayed one by one; every
    /// path a commit in the range touches gets written.
    pub ranges: Vec<String>,
}

/// The ignored entries of `worktree` that writing `planned` would overwrite
/// or delete. An empty list means nothing ignored is in the way.
///
/// # Errors
///
/// Fails closed with a message when Git cannot list the ignored entries,
/// read a tree or a range, or read `core.ignoreCase`; the caller then stops
/// as it would for a clash.
pub fn in_the_way(worktree: &Path, planned: &Planned) -> Result<Vec<InTheWay>, String> {
    let ignored = ignored_entries(worktree)?;
    if ignored.is_empty() {
        return Ok(Vec::new());
    }
    // A case-insensitive file system folds case also when the repository
    // says otherwise (a copied `.git`, a changed volume).
    let fold_case = ignore_case(worktree)? || case_insensitive(worktree);
    let mut written = BTreeSet::new();
    for tree in &planned.trees {
        for path in split_nul(
            &git_out(
                worktree,
                &["ls-tree", "-r", "-z", "--full-tree", "--name-only", tree],
            )?,
            false,
        ) {
            written.insert(path);
        }
    }
    for range in &planned.ranges {
        let out = git_out(
            worktree,
            &[
                "log",
                "-z",
                "--no-renames",
                "--no-ext-diff",
                "--name-only",
                "--format=",
                range,
            ],
        )?;
        for path in split_nul(&out, true) {
            written.insert(path);
        }
    }
    Ok(compare(worktree, &ignored, &written, fold_case))
}

/// The text a stop shows: one line per entry, then the next step.
#[must_use]
pub fn stop_text(found: &[InTheWay], what: &str) -> String {
    let mut text = format!(
        "{what} would overwrite or delete {} ignored {} that Git holds no copy of:",
        found.len(),
        if found.len() == 1 { "entry" } else { "entries" }
    );
    for item in found {
        text.push_str("\n  ");
        text.push_str(&item.line());
    }
    text.push_str(
        "\nnext step: move each entry out of the working tree (or commit it), then run the \
         command again",
    );
    text
}

fn compare(
    worktree: &Path,
    ignored: &[(Vec<u8>, bool)],
    written: &BTreeSet<Vec<u8>>,
    fold_case: bool,
) -> Vec<InTheWay> {
    let fold = |bytes: &[u8]| fold_name(bytes, fold_case);
    // Folded written file -> its name as the tree has it.
    let mut files = std::collections::BTreeMap::new();
    // Folded folder the new state needs -> one file under it.
    let mut folders = std::collections::BTreeMap::new();
    for path in written {
        files.insert(fold(path), path.clone());
        for (at, byte) in path.iter().enumerate() {
            if *byte == b'/' {
                folders
                    .entry(fold(&path[..at]))
                    .or_insert_with(|| path.clone());
            }
        }
    }
    let mut found = Vec::new();
    for (entry, is_folder) in ignored {
        let key = fold(entry);
        if let Some(path) = files.get(&key) {
            found.push(InTheWay {
                ignored: GitName::from_bytes(entry),
                written: GitName::from_bytes(path),
                clash: if *is_folder {
                    Clash::FolderOverFile
                } else {
                    Clash::FileOverFile
                },
            });
            continue;
        }
        // A written file at a folder above the entry.
        if let Some(path) = entry
            .iter()
            .enumerate()
            .filter(|(_, byte)| **byte == b'/')
            .find_map(|(at, _)| files.get(&fold(&entry[..at])))
        {
            found.push(InTheWay {
                ignored: GitName::from_bytes(entry),
                written: GitName::from_bytes(path),
                clash: Clash::InsideFile,
            });
            continue;
        }
        if let Some(path) = folders.get(&key) {
            if !*is_folder {
                found.push(InTheWay {
                    ignored: GitName::from_bytes(entry),
                    written: GitName::from_bytes(path),
                    clash: Clash::FileOverFolder,
                });
                continue;
            }
            // An ignored folder the new state writes into: in the way only
            // where something already sits at a written place inside it.
            let mut prefix = key.clone();
            prefix.push(b'/');
            for (folded, path) in files.range(prefix.clone()..) {
                if !folded.starts_with(&prefix) {
                    break;
                }
                // The folder's length in the tree's own spelling: folding
                // can change the byte length of a name.
                let Some(folder_len) = path
                    .iter()
                    .enumerate()
                    .filter(|(_, byte)| **byte == b'/')
                    .map(|(at, _)| at)
                    .find(|at| fold(&path[..*at]) == key)
                else {
                    continue;
                };
                if let Some(occupied) = occupied_inside(worktree, entry, &path[folder_len + 1..]) {
                    found.push(InTheWay {
                        ignored: GitName::from_bytes(&occupied),
                        written: GitName::from_bytes(path),
                        clash: Clash::InsideFolder,
                    });
                }
            }
        }
    }
    found
}

/// The first place on the way to `rest` inside the ignored `folder` that
/// holds a non-folder, or the whole path when it exists. `None` when every
/// step is a folder or proven absent. A place that cannot be read, or whose
/// name this system cannot represent, is in the way: it may hold an ignored
/// file the command would overwrite. The folder keeps the spelling it has
/// on disk, which can differ from the tree's in case or Unicode form.
fn occupied_inside(worktree: &Path, folder: &[u8], rest: &[u8]) -> Option<Vec<u8>> {
    let mut at = 0;
    loop {
        let end = rest[at..]
            .iter()
            .position(|byte| *byte == b'/')
            .map_or(rest.len(), |offset| at + offset);
        let mut step = folder.to_vec();
        step.push(b'/');
        step.extend_from_slice(&rest[..end]);
        let Ok(relative) = GitName::from_bytes(&step).os_path() else {
            return Some(step);
        };
        match crate::absence::symlink_metadata_optional(&worktree.join(relative)) {
            Ok(None) => return None,
            Ok(Some(meta)) if end == rest.len() || !meta.is_dir() => return Some(step),
            Ok(Some(_)) => at = end + 1,
            Err(_) => return Some(step),
        }
    }
}

/// Ignored entries as `(path, is_folder)`. A wholly ignored folder is one
/// entry (`--directory`), so a large build folder costs one line.
fn ignored_entries(worktree: &Path) -> Result<Vec<(Vec<u8>, bool)>, String> {
    let out = git_out(
        worktree,
        &[
            "ls-files",
            "-z",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
        ],
    )?;
    Ok(split_nul(&out, false)
        .into_iter()
        .map(|mut entry| {
            let is_folder = entry.last() == Some(&b'/');
            if is_folder {
                entry.pop();
            }
            (entry, is_folder)
        })
        .collect())
}

fn ignore_case(worktree: &Path) -> Result<bool, String> {
    let out = super::command()
        .arg("-C")
        .arg(worktree)
        .args(["config", "--get", "--type=bool", "core.ignoreCase"])
        .output()
        .map_err(|error| format!("cannot read core.ignoreCase: {error}"))?;
    if out.status.code() == Some(1) {
        return Ok(false);
    }
    match (out.status.success(), out.stdout.as_slice()) {
        (true, b"true\n") => Ok(true),
        (true, b"false\n") => Ok(false),
        _ => Err("cannot read core.ignoreCase".to_string()),
    }
}

/// Whether the file system under `worktree` finds `.git` also as `.GIT`.
/// Every working tree has a `.git` entry, so the probe writes nothing.
fn case_insensitive(worktree: &Path) -> bool {
    std::fs::symlink_metadata(worktree.join(".git")).is_ok()
        && std::fs::symlink_metadata(worktree.join(".GIT")).is_ok()
}

/// The name as the file system compares it. On macOS a name is one place in
/// its composed and decomposed Unicode forms, so a UTF-8 name is put in NFC
/// there. Case-folded when asked: Unicode lower case for a UTF-8 name, ASCII
/// lower case for any other. Folding more than the file system does only
/// makes the check stop more often, never less.
fn fold_name(bytes: &[u8], fold_case: bool) -> Vec<u8> {
    use unicode_normalization::UnicodeNormalization as _;
    let Ok(text) = std::str::from_utf8(bytes) else {
        return if fold_case {
            bytes.to_ascii_lowercase()
        } else {
            bytes.to_vec()
        };
    };
    let text = if cfg!(target_os = "macos") {
        text.nfc().collect::<String>()
    } else {
        text.to_string()
    };
    if fold_case {
        text.to_lowercase().into_bytes()
    } else {
        text.into_bytes()
    }
}

/// NUL-separated names. `log --format=` puts newlines before each commit's
/// names; `log_output` strips them, which no other listing needs.
fn split_nul(out: &[u8], log_output: bool) -> Vec<Vec<u8>> {
    out.split(|byte| *byte == 0)
        .map(|slice| {
            let start = if log_output {
                slice
                    .iter()
                    .position(|b| *b != b'\n')
                    .unwrap_or(slice.len())
            } else {
                0
            };
            &slice[start..]
        })
        .filter(|slice| !slice.is_empty())
        .map(<[u8]>::to_vec)
        .collect()
}

fn git_out(worktree: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let out = super::command()
        .arg("-C")
        .arg(worktree)
        .args(args)
        .output()
        .map_err(|error| format!("cannot run git {}: {error}", args[0]))?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(format!(
            "git {} failed: {}",
            args[0],
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(paths: &[&str]) -> BTreeSet<Vec<u8>> {
        paths.iter().map(|p| p.as_bytes().to_vec()).collect()
    }

    fn entry(path: &str, folder: bool) -> (Vec<u8>, bool) {
        (path.as_bytes().to_vec(), folder)
    }

    fn clashes(
        ignored: &[(Vec<u8>, bool)],
        written: &[&str],
        fold_case: bool,
    ) -> Vec<(String, Clash)> {
        let dir = tempfile::tempdir().unwrap();
        compare(dir.path(), ignored, &set(written), fold_case)
            .into_iter()
            .map(|item| (item.ignored.display().to_string(), item.clash))
            .collect()
    }

    #[test]
    fn a_file_over_a_file_is_in_the_way() {
        assert_eq!(
            clashes(&[entry("notes.log", false)], &["notes.log"], false),
            [("notes.log".to_string(), Clash::FileOverFile)]
        );
    }

    #[test]
    fn a_folder_over_a_file_is_in_the_way() {
        assert_eq!(
            clashes(&[entry("cache", true)], &["cache"], false),
            [("cache".to_string(), Clash::FolderOverFile)]
        );
    }

    #[test]
    fn an_entry_inside_a_written_file_is_in_the_way() {
        assert_eq!(
            clashes(&[entry("data/a.bin", false)], &["data"], false),
            [("data/a.bin".to_string(), Clash::InsideFile)]
        );
    }

    #[test]
    fn a_file_over_a_folder_is_in_the_way() {
        assert_eq!(
            clashes(&[entry("out", false)], &["out/a.txt"], false),
            [("out".to_string(), Clash::FileOverFolder)]
        );
    }

    #[test]
    fn names_that_differ_in_case_clash_only_when_case_is_folded() {
        assert!(clashes(&[entry("Build.log", false)], &["build.log"], false).is_empty());
        assert_eq!(
            clashes(&[entry("Build.log", false)], &["build.log"], true),
            [("Build.log".to_string(), Clash::FileOverFile)]
        );
    }

    #[test]
    fn an_empty_place_inside_an_ignored_folder_is_not_in_the_way() {
        assert!(clashes(&[entry("target", true)], &["target/keep.txt"], false).is_empty());
    }

    #[test]
    fn an_occupied_place_inside_an_ignored_folder_is_in_the_way() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("target/sub")).unwrap();
        std::fs::write(dir.path().join("target/sub/a.txt"), "kept").unwrap();
        std::fs::write(dir.path().join("target/file"), "kept").unwrap();
        let found = compare(
            dir.path(),
            &[entry("target", true)],
            &set(&["target/sub/a.txt", "target/file/inner", "target/new/x"]),
            false,
        );
        let mut names: Vec<_> = found
            .iter()
            .map(|item| item.ignored.display().to_string())
            .collect();
        names.sort();
        assert_eq!(names, ["target/file", "target/sub/a.txt"]);
    }

    #[test]
    fn an_ignored_link_where_the_new_state_needs_a_folder_is_in_the_way() {
        // `ls-files` lists a link without a slash, also one to a folder.
        assert_eq!(
            clashes(&[entry("deps", false)], &["deps/lib.rs"], false),
            [("deps".to_string(), Clash::FileOverFolder)]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_place_that_cannot_be_read_inside_an_ignored_folder_is_in_the_way() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let locked = dir.path().join("target/locked");
        std::fs::create_dir_all(&locked).unwrap();
        std::fs::write(locked.join("a.txt"), "kept").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        // A user who can still read the folder (root) sees the file itself.
        let readable = std::fs::read_dir(&locked).is_ok();
        let found = compare(
            dir.path(),
            &[entry("target", true)],
            &set(&["target/locked/a.txt"]),
            false,
        );
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        // Before, a place whose metadata could not be read was taken as
        // empty, so the command could overwrite the ignored file there.
        assert_eq!(found.len(), 1, "readable as this user: {readable}");
        assert_eq!(
            found[0].ignored.display().to_string(),
            "target/locked/a.txt"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_link_inside_an_ignored_folder_is_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("cache")).unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("cache/sub")).unwrap();
        let found = compare(
            dir.path(),
            &[entry("cache", true)],
            &set(&["cache/sub/a.txt"]),
            false,
        );
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].ignored.display().to_string(), "cache/sub");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn composed_and_decomposed_names_are_one_place_on_macos() {
        // "é" composed (U+00E9) against "e" with a combining accent.
        assert_eq!(
            clashes(
                &[entry("caf\u{e9}.txt", false)],
                &["cafe\u{301}.txt"],
                false
            )
            .len(),
            1
        );
    }

    #[test]
    fn a_folder_whose_name_differs_in_case_and_length_is_found_on_disk() {
        // "İ" (2 bytes) lower-cases to "i" and a combining dot (3 bytes), so
        // the folder on disk and the tree's spelling differ in length too.
        let dir = tempfile::tempdir().unwrap();
        let on_disk = "\u{130}\u{130}\u{130}";
        std::fs::create_dir_all(dir.path().join(on_disk)).unwrap();
        std::fs::write(dir.path().join(on_disk).join("a.txt"), "kept").unwrap();
        let found = compare(
            dir.path(),
            &[entry(on_disk, true)],
            &set(&["i\u{307}i\u{307}i\u{307}/a.txt"]),
            true,
        );
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].clash, Clash::InsideFolder);
        assert_eq!(
            found[0].ignored.display().to_string(),
            format!("{on_disk}/a.txt")
        );
    }

    #[test]
    fn log_name_output_splits_into_paths() {
        assert_eq!(
            split_nul(b"\na.txt\0b/c.txt\0\0\nd.txt\0", true),
            [b"a.txt".to_vec(), b"b/c.txt".to_vec(), b"d.txt".to_vec()]
        );
    }
}
