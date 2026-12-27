//! The changelog and the fragment folder a new project starts with.
//!
//! This is code in `init`, not an entry in the scaffold manifest: `update`
//! and a later `init` install every manifest entry a project lacks, so an
//! entry would also create a changelog in a project that never asked for
//! one. Nothing here is recorded as managed. The files belong to the project
//! from the first moment, and `--force` never overwrites them.

use std::path::Path;

use super::report::{Action, Report};
use super::state::{
    create_file, guard_beneath_root, write_bytes_if_unchanged, ProjectState, INSTALLED_MANIFEST,
};
use super::{path_exists, ScaffoldError, Shown};

/// The command a person repeats when the changelog changed while it ran.
const INIT_COMMAND: &str = "codeflow init";
const CHANGELOG: &str = "CHANGELOG.md";
const FRAGMENTS: &str = "changelog.d";
/// Git keeps no empty folder, so an empty file holds the place.
const KEEP: &str = "changelog.d/.gitkeep";

/// The empty changelog of `docs/changelog-standard.md`, line for line.
const TEMPLATE: &str = "\
# Changelog

This file says what changes for the users of <project>, newest version first.
It follows [Keep a Changelog 1.1.0](https://keepachangelog.com/en/1.1.0/) and
[Semantic Versioning 2.0.0](https://semver.org/spec/v2.0.0.html).

## [Unreleased]
";

/// Whether this run sets the project up for the first time. An installed
/// manifest says that an earlier setup got as far as this step, also when the
/// state file is gone. A run that was stopped earlier leaves its state file
/// behind, but neither the manifest nor an armed policy, so the next run
/// still counts as the first.
///
/// # Errors
///
/// The installed manifest's presence cannot be established.
pub(super) fn is_first_setup(
    root: &Path,
    previous: Option<&ProjectState>,
) -> Result<bool, ScaffoldError> {
    Ok(!previous.is_some_and(|state| state.policy_armed)
        && !path_exists(&root.join(INSTALLED_MANIFEST))?)
}

/// Creates the changelog and the fragment folder, unless the project already
/// keeps release notes in its top folder: then neither is created, because a
/// second place for the same notes would compete with the first. A file that
/// appears while this runs wins too: nothing is ever replaced.
///
/// # Errors
///
/// The top folder or a file in it cannot be read, or a write fails.
pub(super) fn seed(
    root: &Path,
    project_name: &str,
    report: &mut Report,
) -> Result<(), ScaffoldError> {
    let text = seeded_text(project_name);
    if let Some(found) = existing_notes(root, &text)? {
        report.file_with_notes(
            &found,
            Action::Skipped,
            vec![Shown::fixed(
                "the project's own release notes: left untouched, and no second changelog created",
            )],
        );
        return Ok(());
    }
    for (dest, content) in [(CHANGELOG, text.as_str()), (KEEP, "")] {
        let path = guard_beneath_root(root, Path::new(dest))?;
        if create_file(&path, content.as_bytes())? {
            report.file(dest, Action::Created);
        } else if holds(&path, content)? {
            // From a run that stopped, or from another one at the same time.
            report.file(dest, Action::Unchanged);
        } else if let Some(cut) = cut_short(&path, content)? {
            // A run that stopped while it wrote the file, on a file system
            // without hard links. The whole text holds every byte of it, and
            // it is replaced only while it still holds just those.
            write_bytes_if_unchanged(root, dest, &cut, content.as_bytes(), INIT_COMMAND)?;
            report.file_with_notes(
                dest,
                Action::Created,
                vec![Shown::fixed(
                    "completed: an earlier run stopped while it wrote this file",
                )],
            );
        } else {
            report.file_with_notes(
                dest,
                Action::Skipped,
                vec![Shown::fixed(
                    "created by something else during this run: left untouched",
                )],
            );
            return Ok(());
        }
    }
    Ok(())
}

/// The paths of [`seed`] that belong in the scaffold commit: each is an
/// ordinary file with exactly the content `seed` writes. They are read from
/// the disk right before the commit, so a run that was stopped after `seed`
/// is finished by the next one, and nothing that someone else put under
/// these names is ever staged. The folder's empty file counts only beside
/// the untouched changelog, since on its own it does not say who made it.
///
/// # Errors
///
/// One of the paths cannot be read.
pub(super) fn own_files(root: &Path, project_name: &str) -> Result<Vec<String>, ScaffoldError> {
    let mut own = Vec::new();
    if holds(&root.join(CHANGELOG), &seeded_text(project_name))? {
        own.push(CHANGELOG.to_string());
        let folder = root.join(FRAGMENTS);
        if entry_of(&folder)?.is_some_and(|entry| entry.is_dir()) && holds(&root.join(KEEP), "")? {
            own.push(KEEP.to_string());
        }
    }
    Ok(own)
}

fn seeded_text(project_name: &str) -> String {
    TEMPLATE.replace("<project>", project_name)
}

/// What lies at `path` itself: a link is not followed.
fn entry_of(path: &Path) -> Result<Option<std::fs::Metadata>, ScaffoldError> {
    crate::absence::symlink_metadata_optional(path).map_err(|e| ScaffoldError::io(path, e))
}

/// Whether `path` is an ordinary file, not a link or a folder, that holds
/// exactly `content`. A file of another size is not read.
fn holds(path: &Path, content: &str) -> Result<bool, ScaffoldError> {
    match entry_of(path)? {
        Some(entry) if entry.is_file() && entry.len() == content.len() as u64 => {
            let bytes = std::fs::read(path).map_err(|e| ScaffoldError::io(path, e))?;
            Ok(bytes == content.as_bytes())
        }
        _ => Ok(false),
    }
}

/// The bytes of `path` when it is an ordinary file that holds the start of
/// `content` and less than all of it: what a run that stopped while it wrote
/// the file left there. They are bytes, not text, because the stop can come
/// inside a character of a project name.
fn cut_short(path: &Path, content: &str) -> Result<Option<Vec<u8>>, ScaffoldError> {
    match entry_of(path)? {
        Some(entry) if entry.is_file() && entry.len() < content.len() as u64 => {
            let bytes = std::fs::read(path).map_err(|e| ScaffoldError::io(path, e))?;
            Ok(content.as_bytes().starts_with(&bytes).then_some(bytes))
        }
        _ => Ok(None),
    }
}

/// The first entry in the top folder that holds release notes this module did
/// not write. The names are compared without case, as some file systems do.
fn existing_notes(root: &Path, seeded: &str) -> Result<Option<std::ffi::OsString>, ScaffoldError> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(root).map_err(|e| ScaffoldError::io(root, e))? {
        let entry = entry.map_err(|e| ScaffoldError::io(root, e))?;
        let name = entry.file_name();
        if is_notes_name(&name.to_string_lossy()) && !is_own(&entry, seeded)? {
            found.push(name);
        }
    }
    found.sort();
    Ok(found.into_iter().next())
}

fn is_notes_name(name: &str) -> bool {
    let name = name.to_lowercase();
    let stem = name.split('.').next().unwrap_or_default();
    stem.starts_with("changelog")
        || matches!(
            stem,
            "changes" | "history" | "news" | "releases" | "release-notes" | "release_notes"
        )
}

/// Whether an entry is what [`seed`] itself writes, whole or in part: the
/// untouched template or the start of it, or a real folder with nothing in
/// it but the empty file.
fn is_own(entry: &std::fs::DirEntry, seeded: &str) -> Result<bool, ScaffoldError> {
    let path = entry.path();
    if entry.file_name() == CHANGELOG {
        return Ok(holds(&path, seeded)? || cut_short(&path, seeded)?.is_some());
    }
    // `file_type` does not follow a link, so a link is never our own.
    let kind = entry.file_type().map_err(|e| ScaffoldError::io(&path, e))?;
    if entry.file_name() == FRAGMENTS && kind.is_dir() {
        for inner in std::fs::read_dir(&path).map_err(|e| ScaffoldError::io(&path, e))? {
            let inner = inner.map_err(|e| ScaffoldError::io(&path, e))?;
            if inner.file_name() != ".gitkeep" || !holds(&inner.path(), "")? {
                return Ok(false);
            }
        }
        return Ok(true);
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::super::state::interruption;
    use super::super::{init, DirSource, InitAnswers, InitOptions, Tier};
    use super::*;

    fn read(root: &Path, dest: &str) -> String {
        std::fs::read_to_string(root.join(dest)).unwrap()
    }

    fn seed_in(root: &Path) -> Result<(Report, Vec<String>), ScaffoldError> {
        let mut report = Report::default();
        seed(root, "sample", &mut report)?;
        Ok((report, own_files(root, "sample")?))
    }

    /// Assets with one managed file, so that a test can stop at every write.
    fn small_assets() -> (tempfile::TempDir, DirSource, InitOptions) {
        let assets = tempfile::tempdir().unwrap();
        std::fs::create_dir(assets.path().join("base")).unwrap();
        std::fs::write(
            assets.path().join("base/scaffold-manifest.toml"),
            "schema_version = 1\n\n[[entry]]\nsrc = \"a.md\"\ndest = \"a.md\"\nownership = \"managed\"\ntiers = [\"minimal\"]\n",
        )
        .unwrap();
        std::fs::write(assets.path().join("base/a.md"), "a\n").unwrap();
        let source = DirSource::new(assets.path());
        let options = InitOptions {
            tier: Some(Tier::Minimal),
            force: false,
            binary_version: "9.9.9".to_string(),
            answers: InitAnswers::default(),
        };
        (assets, source, options)
    }

    fn project(dir: &Path, name: &str) -> std::path::PathBuf {
        let root = dir.join(name).join("sample");
        std::fs::create_dir_all(&root).unwrap();
        crate::fixture_tests::own_repository(&root);
        root
    }

    fn is_committed(root: &Path, dest: &str) -> bool {
        let repo = git2::Repository::open(root).unwrap();
        let tree = repo.head().unwrap().peel_to_tree().unwrap();
        tree.get_path(Path::new(dest)).is_ok()
    }

    fn assert_seeded(root: &Path) {
        assert_eq!(
            read(root, CHANGELOG),
            TEMPLATE.replace("<project>", "sample")
        );
        assert_eq!(read(root, KEEP), "");
    }

    /// The standard is what people read and this template is what they get,
    /// so the two must not drift apart.
    #[test]
    fn the_template_is_the_one_in_the_standard() {
        let standard = include_str!("../../../../docs/changelog-standard.md").replace("\r\n", "\n");
        let block = standard
            .split_once("## Template for an empty changelog\n")
            .and_then(|(_, rest)| rest.split_once("```markdown\n"))
            .and_then(|(_, rest)| rest.split_once("```"))
            .expect("the standard shows the empty changelog")
            .0;
        assert_eq!(TEMPLATE, block);
    }

    #[test]
    fn a_folder_without_notes_gets_both() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("newsletter.md"), "not release notes\n").unwrap();
        let (report, written) = seed_in(dir.path()).unwrap();
        assert_seeded(dir.path());
        assert_eq!(written, [CHANGELOG, KEEP]);
        assert_eq!(report.count(Action::Created), 2);
    }

    #[test]
    fn release_notes_under_any_usual_name_stop_the_seed() {
        for name in [
            "CHANGELOG.md",
            "changelog.md",
            "ChangeLog",
            "CHANGELOG-ARCHIVE.md",
            "CHANGES.rst",
            "HISTORY.md",
            "NEWS",
            "Release-Notes.md",
        ] {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join(name), "own notes\n").unwrap();
            let (report, written) = seed_in(dir.path()).unwrap();
            assert_eq!(read(dir.path(), name), "own notes\n", "{name}");
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1, "{name}");
            assert!(written.is_empty(), "{name}");
            assert_eq!(report.count(Action::Skipped), 1, "{name}");
        }
    }

    #[test]
    fn a_fragment_folder_in_use_stops_the_seed() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(FRAGMENTS)).unwrap();
        std::fs::write(dir.path().join("changelog.d/12.fix"), "own note\n").unwrap();
        let (_, written) = seed_in(dir.path()).unwrap();
        assert!(written.is_empty());
        assert!(!dir.path().join(CHANGELOG).exists());
        assert!(!dir.path().join(KEEP).exists());
    }

    /// A file where the folder belongs, and bytes that are not text.
    #[test]
    fn unexpected_content_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(FRAGMENTS), "a file\n").unwrap();
        assert!(seed_in(dir.path()).unwrap().1.is_empty());
        assert_eq!(read(dir.path(), FRAGMENTS), "a file\n");

        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(CHANGELOG), b"\xff\xfe").unwrap();
        assert!(seed_in(dir.path()).unwrap().1.is_empty());
        assert_eq!(
            std::fs::read(dir.path().join(CHANGELOG)).unwrap(),
            b"\xff\xfe"
        );
        assert!(!dir.path().join(FRAGMENTS).exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_left_alone_and_never_written_through() {
        for name in [CHANGELOG, FRAGMENTS] {
            let dir = tempfile::tempdir().unwrap();
            let outside = tempfile::tempdir().unwrap();
            let target = outside.path().join("target");
            std::os::unix::fs::symlink(&target, dir.path().join(name)).unwrap();
            assert!(seed_in(dir.path()).unwrap().1.is_empty(), "{name}");
            assert!(!target.exists(), "{name}");
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1, "{name}");
        }
    }

    /// A failed read is an error, never "there is no changelog". The file has
    /// the size of the template, since another size needs no read.
    #[cfg(unix)]
    #[test]
    fn a_changelog_that_cannot_be_read_is_an_error() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CHANGELOG);
        let notes = "x".repeat(seeded_text("sample").len());
        std::fs::write(&path, &notes).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read(&path).is_ok() {
            return; // a privileged account reads everything
        }
        assert!(matches!(seed_in(dir.path()), Err(ScaffoldError::Io { .. })));
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(read(dir.path(), CHANGELOG), notes);
        assert!(!dir.path().join(FRAGMENTS).exists());
    }

    #[test]
    fn two_runs_at_once_leave_whole_files() {
        for _ in 0..20 {
            let dir = tempfile::tempdir().unwrap();
            let start = std::sync::Barrier::new(2);
            std::thread::scope(|scope| {
                let runs = [(); 2].map(|()| {
                    scope.spawn(|| {
                        start.wait();
                        seed_in(dir.path()).map(|_| ())
                    })
                });
                for run in runs {
                    run.join().unwrap().unwrap();
                }
            });
            assert_seeded(dir.path());
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
        }
    }

    /// An `init` stopped at any write is completed by the next one, with the
    /// changelog and the folder in the scaffold commit.
    #[test]
    fn an_interrupted_init_is_completed_by_the_next() {
        let (_assets, source, options) = small_assets();
        let dir = tempfile::tempdir().unwrap();
        interruption::arm(None);
        init(&source, &project(dir.path(), "whole"), &options).unwrap();
        let writes = interruption::completed();
        let position = |dest: &str| {
            writes
                .iter()
                .position(|(path, _)| path.ends_with(dest))
                .expect("init writes this file")
        };
        // The records come after the two files, and a stop between them too.
        assert!(position(KEEP) < position(INSTALLED_MANIFEST));
        assert!(position(INSTALLED_MANIFEST) + 1 < writes.len());
        for stop in 0..writes.len() {
            let root = project(dir.path(), &format!("stop-{stop}"));
            interruption::arm(Some(stop));
            assert!(init(&source, &root, &options).is_err(), "stop {stop}");
            interruption::arm(None);
            init(&source, &root, &options).unwrap();
            assert_seeded(&root);
            for dest in [CHANGELOG, KEEP] {
                assert!(is_committed(&root, dest), "stop {stop}: {dest}");
            }
        }
    }

    /// On a file system without hard links, a run that stops while it writes
    /// the changelog leaves the start of it. The next run completes it at
    /// every point it could have stopped, and commits it.
    #[test]
    fn a_changelog_cut_short_is_completed_by_the_next_run() {
        let whole = seeded_text("sample");
        for cut in 0..whole.len() {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join(CHANGELOG), &whole[..cut]).unwrap();
            let (report, written) = seed_in(dir.path()).unwrap();
            assert_seeded(dir.path());
            assert_eq!(written, [CHANGELOG, KEEP], "cut at {cut}");
            let line = report
                .files
                .iter()
                .find(|file| file.dest == CHANGELOG)
                .expect("the report names the changelog");
            assert_eq!(line.action, Action::Created, "cut at {cut}");
            assert!(line.notes[0].contains("completed"), "cut at {cut}");
        }
        let (_assets, source, options) = small_assets();
        let dir = tempfile::tempdir().unwrap();
        let root = project(dir.path(), "cut");
        std::fs::write(root.join(CHANGELOG), &whole[..whole.len() / 2]).unwrap();
        init(&source, &root, &options).unwrap();
        assert_seeded(&root);
        for dest in [CHANGELOG, KEEP] {
            assert!(is_committed(&root, dest), "{dest}");
        }
    }

    /// A stop inside a character of the project name leaves bytes that are
    /// not text. The next run still sees its own cut and completes it.
    #[test]
    fn a_changelog_cut_inside_a_character_is_completed() {
        let whole = seeded_text("café");
        let at = whole.find('é').expect("the text names the project") + 1;
        assert!(!whole.is_char_boundary(at));
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(CHANGELOG), &whole.as_bytes()[..at]).unwrap();
        let mut report = Report::default();
        seed(dir.path(), "café", &mut report).unwrap();
        assert_eq!(read(dir.path(), CHANGELOG), whole);
        let line = report
            .files
            .iter()
            .find(|file| file.dest == CHANGELOG)
            .expect("the report names the changelog");
        assert_eq!(line.action, Action::Created);
        assert!(line.notes[0].contains("completed"));
        assert_eq!(own_files(dir.path(), "café").unwrap(), [CHANGELOG, KEEP]);
    }

    /// Notes saved into a cut-short changelog while the run completes it stay
    /// as they are: the run stops and says to run it again. Notes saved
    /// before the run looks at the file stay too: the run finds a changelog
    /// it did not write and leaves it alone.
    #[test]
    fn notes_saved_into_a_cut_changelog_meanwhile_stay() {
        let whole = seeded_text("sample");
        let notes = format!("{whole}\n## [1.0.0] - 2026-01-01\n\n- Own note.\n");

        // While the run completes the cut text. The first write of the name
        // is the attempt to create it, which finds it taken; the second is
        // the completion.
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(CHANGELOG), &whole[..10]).unwrap();
        let saved = notes.clone();
        interruption::arm(None);
        interruption::before_write_of(CHANGELOG, move |_| {
            interruption::before_write_of(CHANGELOG, move |path| {
                std::fs::write(path, saved).unwrap();
            });
        });
        let error = seed_in(dir.path()).unwrap_err();
        assert!(
            matches!(error, ScaffoldError::ChangedMeanwhile { .. }),
            "{error}"
        );
        assert_eq!(read(dir.path(), CHANGELOG), notes);
        assert!(own_files(dir.path(), "sample").unwrap().is_empty());

        // Before the run reads the cut text.
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(CHANGELOG), &whole[..10]).unwrap();
        let saved = notes.clone();
        interruption::arm(None);
        interruption::before_write_of(CHANGELOG, move |path| {
            std::fs::write(path, saved).unwrap();
        });
        let (report, written) = seed_in(dir.path()).unwrap();
        let line = report
            .files
            .iter()
            .find(|file| file.dest == CHANGELOG)
            .expect("the report names the changelog");
        assert_eq!(line.action, Action::Skipped);
        assert!(written.is_empty(), "{written:?}");
        assert_eq!(read(dir.path(), CHANGELOG), notes);
        assert!(own_files(dir.path(), "sample").unwrap().is_empty());
    }

    /// Something that takes one of the two names after `init` has looked, and
    /// before it writes, stays as it is and is not committed.
    #[test]
    fn a_name_taken_during_the_run_is_left_to_its_owner() {
        let (_assets, source, options) = small_assets();
        let dir = tempfile::tempdir().unwrap();
        for (dest, folder) in [
            (CHANGELOG, false),
            (CHANGELOG, true),
            (KEEP, false),
            (KEEP, true),
        ] {
            let case = format!("{dest}, folder: {folder}");
            let root = project(dir.path(), &case.replace('/', "-").replace(": ", "-"));
            interruption::arm(None);
            interruption::before_write_of(dest, move |path| {
                let file = if folder {
                    std::fs::create_dir(path).unwrap();
                    path.join("note.txt")
                } else {
                    path.to_path_buf()
                };
                std::fs::write(file, "someone else's\n").unwrap();
            });
            let report = init(&source, &root, &options).unwrap();
            let theirs = if folder {
                format!("{dest}/note.txt")
            } else {
                dest.to_string()
            };
            assert_eq!(read(&root, &theirs), "someone else's\n", "{case}");
            assert!(!is_committed(&root, dest), "{case}");
            assert_eq!(is_committed(&root, CHANGELOG), dest == KEEP, "{case}");
            assert_eq!(root.join(FRAGMENTS).exists(), dest == KEEP, "{case}");
            let line = report
                .files
                .iter()
                .find(|file| file.dest == dest)
                .expect("the report names the path");
            assert_eq!(line.action, Action::Skipped, "{case}");
            assert!(line.notes[0].contains("left untouched"), "{case}");
            let left: Vec<_> = std::fs::read_dir(&root)
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .filter(|name| name.to_string_lossy().ends_with(".tmp"))
                .collect();
            assert!(left.is_empty(), "{case}: {left:?}");
        }
    }

    /// What is staged is decided right before the commit, by what lies there
    /// then: only the two ordinary files, untouched.
    #[test]
    fn only_the_untouched_files_count_as_own() {
        let seeded = || {
            let dir = tempfile::tempdir().unwrap();
            assert_eq!(seed_in(dir.path()).unwrap().1, [CHANGELOG, KEEP]);
            dir
        };
        let own = |dir: &tempfile::TempDir| own_files(dir.path(), "sample").unwrap();

        let dir = seeded();
        std::fs::remove_file(dir.path().join(KEEP)).unwrap();
        std::fs::create_dir(dir.path().join(KEEP)).unwrap();
        assert_eq!(own(&dir), [CHANGELOG]);

        let dir = seeded();
        std::fs::write(dir.path().join(KEEP), "text").unwrap();
        assert_eq!(own(&dir), [CHANGELOG]);

        let dir = seeded();
        let mut text = read(dir.path(), CHANGELOG);
        text.push_str("\n- A note.\n");
        std::fs::write(dir.path().join(CHANGELOG), text).unwrap();
        assert!(own(&dir).is_empty());

        #[cfg(unix)]
        {
            let dir = seeded();
            let outside = tempfile::tempdir().unwrap();
            std::fs::write(outside.path().join(".gitkeep"), "").unwrap();
            std::fs::remove_dir_all(dir.path().join(FRAGMENTS)).unwrap();
            std::os::unix::fs::symlink(outside.path(), dir.path().join(FRAGMENTS)).unwrap();
            assert_eq!(own(&dir), [CHANGELOG]);
        }
    }
}
