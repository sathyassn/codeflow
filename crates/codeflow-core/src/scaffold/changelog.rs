//! The changelog and the fragment folder a new project starts with.
//!
//! This is code in `init`, not an entry in the scaffold manifest: `update`
//! and a later `init` install every manifest entry a project lacks, so an
//! entry would also create a changelog in a project that never asked for
//! one. Nothing here is recorded as managed. The files belong to the project
//! from the first moment, and `--force` never overwrites them.

use std::path::Path;

use super::report::{Action, Report};
use super::state::{guard_beneath_root, write_file, ProjectState, INSTALLED_MANIFEST};
use super::{path_exists, ScaffoldError, Shown};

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

/// Whether this run sets the project up for the first time. A run that was
/// stopped early leaves its state file behind, but neither the installed
/// manifest nor an armed policy, so the next run still counts as the first.
///
/// # Errors
///
/// The installed manifest's presence cannot be established.
pub(super) fn is_first_setup(
    root: &Path,
    previous: Option<&ProjectState>,
) -> Result<bool, ScaffoldError> {
    match previous {
        None => Ok(true),
        Some(state) => Ok(!state.policy_armed && !path_exists(&root.join(INSTALLED_MANIFEST))?),
    }
}

/// Creates the changelog and the fragment folder, unless the project already
/// keeps release notes in its top folder: then neither is created, because a
/// second place for the same notes would compete with the first.
///
/// # Errors
///
/// The top folder or a file in it cannot be read, or a write fails.
pub(super) fn seed(
    root: &Path,
    project_name: &str,
    report: &mut Report,
    written: &mut Vec<String>,
) -> Result<(), ScaffoldError> {
    let text = TEMPLATE.replace("<project>", project_name);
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
        // Already there only with the same content, from a run that stopped.
        if path_exists(&path)? {
            report.file(dest, Action::Unchanged);
        } else {
            write_file(&path, content.as_bytes())?;
            report.file(dest, Action::Created);
        }
        written.push(dest.to_string());
    }
    Ok(())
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
/// untouched template, or a real folder with nothing in it but hidden files.
fn is_own(entry: &std::fs::DirEntry, seeded: &str) -> Result<bool, ScaffoldError> {
    let path = entry.path();
    // `file_type` does not follow a link, so a link is never our own.
    let kind = entry.file_type().map_err(|e| ScaffoldError::io(&path, e))?;
    if entry.file_name() == CHANGELOG && kind.is_file() {
        let bytes = std::fs::read(&path).map_err(|e| ScaffoldError::io(&path, e))?;
        return Ok(bytes == seeded.as_bytes());
    }
    if entry.file_name() == FRAGMENTS && kind.is_dir() {
        for inner in std::fs::read_dir(&path).map_err(|e| ScaffoldError::io(&path, e))? {
            let inner = inner.map_err(|e| ScaffoldError::io(&path, e))?;
            if !inner.file_name().to_string_lossy().starts_with('.') {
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
        let mut written = Vec::new();
        seed(root, "sample", &mut report, &mut written)?;
        Ok((report, written))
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

    /// A failed read is an error, never "there is no changelog".
    #[cfg(unix)]
    #[test]
    fn a_changelog_that_cannot_be_read_is_an_error() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CHANGELOG);
        std::fs::write(&path, "own notes\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read(&path).is_ok() {
            return; // a privileged account reads everything
        }
        assert!(matches!(seed_in(dir.path()), Err(ScaffoldError::Io { .. })));
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(read(dir.path(), CHANGELOG), "own notes\n");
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
        let dir = tempfile::tempdir().unwrap();
        interruption::arm(None);
        let project = |name: &str| {
            let root = dir.path().join(name).join("sample");
            std::fs::create_dir_all(&root).unwrap();
            crate::fixture_tests::own_repository(&root);
            root
        };
        init(&source, &project("whole"), &options).unwrap();
        let writes = interruption::completed();
        let last = writes
            .iter()
            .position(|(path, _)| path.ends_with(KEEP))
            .expect("init writes the folder's file");
        // Up to and including the write that follows the folder's file: the
        // installed manifest, which marks the setup as recorded.
        for stop in 0..=last + 1 {
            let root = project(&format!("stop-{stop}"));
            interruption::arm(Some(stop));
            assert!(init(&source, &root, &options).is_err(), "stop {stop}");
            interruption::arm(None);
            init(&source, &root, &options).unwrap();
            assert_seeded(&root);
            let repo = git2::Repository::open(&root).unwrap();
            let tree = repo.head().unwrap().peel_to_tree().unwrap();
            for dest in [CHANGELOG, KEEP] {
                assert!(
                    tree.get_path(Path::new(dest)).is_ok(),
                    "stop {stop}: {dest} is committed"
                );
            }
        }
    }
}
