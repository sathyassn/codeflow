//! TSK-1773: `codeflow ci` judges the notes a change adds to the changelog
//! at the level of `git.changelog_standard`, and leaves old text alone.

use std::path::Path;
use std::process::{Output, Stdio};

use super::{ci_with_body, codeflow, git, git_command, output_text, run_in, FULL_BODY};

const RULE: &str = "policy rule git.changelog_standard";

/// Old text in a form the standard does not know.
const OLD: &str = "\
# Changelog

## [1.0.0]

- Everything (TSK-1).

[1.0.0]: http://example.com/1.0.0
";

const GOOD: &str = "\
## [1.1.0] - 2026-12-23

The export is faster.
The search finds more.

### Fixed

- The search finds names with an accent.

[1.1.0]: https://example.com/compare/v1.0.0...v1.1.0

";

fn write(root: &Path, path: &str, text: impl AsRef<[u8]>) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn commit(root: &Path, message: &str) {
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", message]);
}

/// `main` with the old changelog, an archive and the key at `level`; the
/// checkout is on `feat/x`, without a commit of its own.
fn fixture(level: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-qb", "main"]);
    git(root, &["config", "user.email", "t@example.com"]);
    git(root, &["config", "user.name", "t"]);
    let key = if level.is_empty() {
        String::new()
    } else {
        format!(r#","changelog_standard":"{level}""#)
    };
    write(
        root,
        ".codeflow/policy.json",
        format!(r#"{{"schema_version":1,"git":{{"product_paths":["src/**"]{key}}}}}"#),
    );
    write(root, "CHANGELOG.md", OLD);
    write(
        root,
        "CHANGELOG-ARCHIVE.md",
        "# Old\n\n## 0.9.0\n\nAs it was.\n",
    );
    commit(root, "chore: seed the fixture");
    git(root, &["switch", "-qc", "feat/x"]);
    dir
}

fn with(version: &str) -> String {
    OLD.replace("## [1.0.0]", &format!("{version}## [1.0.0]"))
}

const RANGE: [&str; 7] = [
    "ci", "--base", "main", "--head", "HEAD", "--branch", "feat/x",
];

fn ci(root: &Path) -> Output {
    run_in(root, &RANGE)
}

#[test]
fn a_mistake_is_named_with_file_line_and_form_at_the_configured_level() {
    let bad = with(&GOOD.replace(" - 2026-12-23", ""));
    for (level, code, verdict) in [
        ("block", 1, Some("BLOCKED")),
        ("warn", 0, Some("warning")),
        ("off", 0, None),
        ("", 0, None),
    ] {
        let dir = fixture(level);
        let root = dir.path();
        write(root, "CHANGELOG.md", &bad);
        commit(root, "docs: add the next version");
        let out = ci(root);
        let text = output_text(&out);
        assert_eq!(out.status.code(), Some(code), "{level}: {text}");
        let Some(verdict) = verdict else {
            assert!(!text.contains(RULE), "{level}: {text}");
            assert!(!text.contains("changelog,"), "{level}: {text}");
            continue;
        };
        assert_eq!(text.matches(RULE).count(), 1, "{level}: {text}");
        assert!(
            text.contains(&format!("{verdict} — {RULE} ({level})")),
            "{level}: {text}"
        );
        assert!(
            text.contains("CHANGELOG.md:3: version 1.1.0 has no date"),
            "{level}: {text}"
        );
        assert!(
            text.contains("sanctioned: edit CHANGELOG.md: write `## [1.1.0] - YYYY-MM-DD`"),
            "{level}: {text}"
        );
    }
}

#[test]
fn a_good_version_above_old_text_passes_at_block() {
    let dir = fixture("block");
    let root = dir.path();
    write(root, "CHANGELOG.md", with(GOOD));
    commit(root, "docs: add the next version");
    let out = ci(root);
    let text = output_text(&out);
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(
        text.contains("clean") && text.contains("changelog"),
        "{text}"
    );
}

#[test]
fn a_value_outside_the_three_stops_the_run() {
    for value in [r#""allow""#, r#""strict""#, "true", "null"] {
        let dir = fixture("off");
        let root = dir.path();
        write(
            root,
            ".codeflow/policy.json",
            format!(r#"{{"schema_version":1,"git":{{"changelog_standard":{value}}}}}"#),
        );
        let out = ci(root);
        let text = output_text(&out);
        assert_eq!(out.status.code(), Some(2), "{value}: {text}");
        assert!(text.contains("git.changelog_standard"), "{value}: {text}");
    }
}

#[test]
fn a_change_cannot_switch_off_its_own_check() {
    let dir = fixture("block");
    let root = dir.path();
    write(root, "CHANGELOG.md", with("## [1.1.0]\n\n"));
    write(
        root,
        ".codeflow/policy.json",
        r#"{"schema_version":1,"git":{"changelog_standard":"off"}}"#,
    );
    commit(root, "docs: add the next version");
    let text = output_text(&ci(root));
    assert!(text.contains(&format!("BLOCKED — {RULE}")), "{text}");
}

#[test]
fn a_note_and_wording_only_warn_at_block() {
    let dir = fixture("block");
    let root = dir.path();
    write(
        root,
        "changelog.d/a.md",
        "### Improved\n\n- It is faster.\n",
    );
    write(root, "changelog.d/b.md", b"### Fixed\n\n- \xff\n");
    write(root, "changelog.d/c.txt", "not a note\n");
    // The file that keeps an empty folder in Git is no note either.
    write(root, "changelog.d/.gitkeep", "### Improved\n\n- No note.\n");
    write(
        root,
        "CHANGELOG.md",
        with(&GOOD.replace("an accent.", "an accent (TSK-7).")),
    );
    commit(root, "docs: add notes");
    let out = ci(root);
    let text = output_text(&out);
    assert_eq!(out.status.code(), Some(0), "{text}");
    for expected in [
        "changelog.d/a.md:1: `### Improved` is no group",
        "changelog.d/b.md: the file is not UTF-8 text",
        "CHANGELOG.md:10: the entry has the number `TSK-7`",
    ] {
        assert!(text.contains(expected), "{expected}: {text}");
    }
    assert_eq!(text.matches(&format!("{RULE} (warn)")).count(), 3, "{text}");
}

#[test]
fn an_archive_that_changes_or_goes_is_refused() {
    for (change, expected) in [
        (
            Some("# Old\n\n## 0.9.0\n\nAs it is.\n"),
            "CHANGELOG-ARCHIVE.md:5: the archive differs",
        ),
        (None, "CHANGELOG-ARCHIVE.md: the archive is gone"),
    ] {
        let dir = fixture("block");
        let root = dir.path();
        match change {
            Some(text) => write(root, "CHANGELOG-ARCHIVE.md", text),
            None => std::fs::remove_file(root.join("CHANGELOG-ARCHIVE.md")).unwrap(),
        }
        commit(root, "docs: touch the archive");
        let out = ci(root);
        let text = output_text(&out);
        assert_eq!(out.status.code(), Some(1), "{text}");
        assert!(text.contains(expected), "{text}");
    }
}

#[test]
fn a_changelog_that_is_no_plain_text_is_refused() {
    let dir = fixture("block");
    let root = dir.path();
    write(root, "CHANGELOG.md", b"# Changelog\n\n\xff\xfe\n");
    commit(root, "docs: break the file");
    let out = ci(root);
    let text = output_text(&out);
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(
        text.contains("CHANGELOG.md: the file is not UTF-8 text, so it cannot be checked"),
        "{text}"
    );
    #[cfg(unix)]
    {
        std::fs::remove_file(root.join("CHANGELOG.md")).unwrap();
        std::os::unix::fs::symlink("other.md", root.join("CHANGELOG.md")).unwrap();
        commit(root, "docs: link the file");
        let text = output_text(&ci(root));
        assert!(
            text.contains("BLOCKED") && text.contains("CHANGELOG.md: the file is a symbolic link"),
            "{text}"
        );
    }
}

/// The archive is the same on both sides, so only this check reads it. When
/// Git lost its content, the check says so and does not pass.
#[test]
fn a_failed_read_is_refused_and_not_passed() {
    let dir = fixture("block");
    let root = dir.path();
    write(root, "guide.md", "# Guide\n");
    commit(root, "docs: add a guide");
    assert_eq!(ci(root).status.code(), Some(0));
    let id = git_command(root)
        .args(["rev-parse", "HEAD:CHANGELOG-ARCHIVE.md"])
        .output()
        .unwrap();
    let id = String::from_utf8(id.stdout).unwrap();
    let object = root
        .join(".git/objects")
        .join(&id[..2])
        .join(id[2..].trim());
    std::fs::remove_file(object).unwrap();
    let out = ci(root);
    let text = output_text(&out);
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(
        text.contains(&format!("BLOCKED — {RULE}")) && text.contains("cannot be checked"),
        "{text}"
    );
}

/// A file somebody edits meanwhile and a second run change nothing, and a
/// run leaves nothing behind that a stopped one could leave half done.
#[test]
fn two_runs_at_once_judge_the_commits_and_write_nothing() {
    let dir = fixture("block");
    let root = dir.path();
    write(
        root,
        "CHANGELOG.md",
        with(&GOOD.replace("### Fixed", "### Repaired")),
    );
    commit(root, "docs: add the next version");
    write(root, "CHANGELOG.md", "half a fi");
    let status = || {
        let out = git_command(root)
            .args(["status", "--porcelain", "--ignored"])
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap()
    };
    let before = status();
    let start = || {
        codeflow()
            .args(RANGE)
            .current_dir(root)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };
    let (first, second) = (start(), start());
    for run in [first, second] {
        let out = run.wait_with_output().unwrap();
        let text = output_text(&out);
        assert_eq!(out.status.code(), Some(1), "{text}");
        assert!(
            text.contains("CHANGELOG.md:8: `### Repaired` is no group"),
            "{text}"
        );
        assert_eq!(text.matches(RULE).count(), 1, "{text}");
    }
    assert_eq!(status(), before);
}

#[test]
fn a_pull_request_is_reminded_of_a_missing_entry() {
    let missing = "the change touches product paths, and no new entry says what users notice";
    let silent = "the change is declared as breaking, and no new entry says so";
    let dir = fixture("block");
    let root = dir.path();
    write(root, "src/lib.rs", "pub fn run() {}\n");
    commit(root, "feat: add a function");
    let text = output_text(&ci_with_body(root, FULL_BODY));
    assert!(text.contains(missing) && !text.contains(silent), "{text}");
    assert!(text.contains(&format!("{RULE} (warn)")), "{text}");
    // No user notices it, says the author. A push has nobody to ask.
    let quiet = FULL_BODY.replace("- Impact: patch", "- Impact: none");
    assert_ne!(quiet, FULL_BODY);
    assert!(!output_text(&ci_with_body(root, &quiet)).contains(RULE));
    assert!(!output_text(&ci(root)).contains(RULE));
    // A breaking change needs a breaking entry, not just any.
    let breaking = FULL_BODY.replace("- Breaking: no", "- Breaking: yes");
    write(root, "changelog.d/a.md", "### Changed\n\n- It is faster.\n");
    commit(root, "docs: add a note");
    assert!(!output_text(&ci_with_body(root, FULL_BODY)).contains(RULE));
    let text = output_text(&ci_with_body(root, &breaking));
    assert!(text.contains(silent), "{text}");
    write(
        root,
        "changelog.d/a.md",
        "### Changed\n\n- **Breaking: the list is gone.** Use the table.\n",
    );
    commit(root, "docs: say what breaks");
    assert!(!output_text(&ci_with_body(root, &breaking)).contains(RULE));
}
