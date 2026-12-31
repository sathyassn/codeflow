//! `codeflow update` deletes only files it wrote itself: a file found with
//! the shipped bytes stays when it is no longer shipped, a run cut off at
//! any write leaves a state the next run cleans whether the `[ui]` part
//! stays or goes, an open `.new` proposal does not stop a drop, and a file
//! that stays is named once. Also the one-time line for
//! `git.pr_one_task = "block"` on the update that crosses to 4.4.0.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::super::state::{interruption, InstalledManifest, ProjectState, PROJECT_TOML};
use super::super::{DirSource, ScaffoldError, Shown, Tier};
#[cfg(unix)]
use super::KEPT_NOT_A_FILE_ORPHAN;
use super::{update, Action, Report, UpdateOptions, FOUND_NOTE, KEPT_PREEXISTING_ORPHAN};

const KEEP: &str = "keep.md";
const ONE: &str = "ui/one.md";
const TWO: &str = "ui/deep/two.txt";
const THREE: &str = "ui/three.md";
const SKILL: &str = "[ui]\nparts = [\"skill\"]\n";
const POLICY: &str = ".codeflow/policy.json";

const MANIFEST: &str = r#"schema_version = 1

[[entry]]
src = "keep.md"
dest = "keep.md"
ownership = "managed"
tiers = ["minimal"]

[[entry]]
src = "one.md"
dest = "ui/one.md"
ownership = "managed"
tiers = ["minimal"]
ui_parts = ["skill"]

[[entry]]
src = "two.txt"
dest = "ui/deep/two.txt"
ownership = "managed"
tiers = ["minimal"]
ui_parts = ["skill"]
merge = false

[[entry]]
src = "three.md"
dest = "ui/three.md"
ownership = "managed"
tiers = ["minimal"]
ui_parts = ["skill"]
"#;

/// Shipped assets whose `one.md` and `two.txt` hold `one` and `two`.
fn assets(one: &str, two: &str) -> (tempfile::TempDir, DirSource) {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("base");
    std::fs::create_dir_all(&base).unwrap();
    std::fs::write(base.join("scaffold-manifest.toml"), MANIFEST).unwrap();
    std::fs::write(base.join("keep.md"), "keep\n").unwrap();
    std::fs::write(base.join("one.md"), one).unwrap();
    std::fs::write(base.join("two.txt"), two).unwrap();
    std::fs::write(base.join("three.md"), "three\n").unwrap();
    let source = DirSource::new(dir.path());
    (dir, source)
}

/// A project at `version` with `ui` as its `[ui]` section.
fn project(root: &Path, version: &str, ui: Option<&str>) {
    std::fs::create_dir_all(root).unwrap();
    ProjectState {
        schema_version: 1,
        tier: Tier::Minimal,
        scaffold_version: version.to_string(),
        stack: "generic".to_string(),
        areas: vec![],
        policy_armed: true,
        git_hooks: "wired".to_string(),
        permission_preset: "default".to_string(),
        product_one_liner: "Fixture project".to_string(),
        release_rules: Some(1),
        file_size_rule: None,
    }
    .store(root)
    .unwrap();
    set_ui(root, ui);
}

fn set_ui(root: &Path, ui: Option<&str>) {
    let path = root.join(PROJECT_TOML);
    let mut table: toml::Table = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    table.remove("ui");
    let mut text = toml::to_string(&table).unwrap();
    if let Some(ui) = ui {
        text.push('\n');
        text.push_str(ui);
    }
    std::fs::write(&path, text).unwrap();
}

fn run(source: &DirSource, root: &Path) -> Result<Report, ScaffoldError> {
    update(
        source,
        root,
        &UpdateOptions {
            force: false,
            binary_version: "4.4.0".to_string(),
            diff_out: None,
        },
    )
}

fn installed(root: &Path) -> InstalledManifest {
    InstalledManifest::load_or_default(root, "4.4.0").unwrap()
}

fn write(root: &Path, dest: &str, text: &str) {
    let path = root.join(dest);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn read(root: &Path, dest: &str) -> String {
    std::fs::read_to_string(root.join(dest)).unwrap()
}

/// The notes the report gives `dest`, joined; empty when it is not named.
fn named(report: &Report, dest: &str) -> String {
    report
        .files
        .iter()
        .filter(|file| file.dest.as_str() == dest)
        .flat_map(|file| file.notes.iter().map(|note| note.as_str().to_string()))
        .collect::<Vec<_>>()
        .join(" | ")
}

fn is_named(report: &Report, dest: &str) -> bool {
    report.files.iter().any(|file| file.dest.as_str() == dest)
}

/// Every file, link and folder under `root`, with what it holds.
fn snapshot(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, Option<Vec<u8>>>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let rel = path.strip_prefix(root).unwrap().to_path_buf();
            let meta = std::fs::symlink_metadata(&path).unwrap();
            if meta.file_type().is_symlink() {
                let target = std::fs::read_link(&path).unwrap();
                out.insert(
                    rel,
                    Some(target.to_string_lossy().into_owned().into_bytes()),
                );
            } else if meta.is_dir() {
                out.insert(rel, None);
                walk(root, &path, out);
            } else {
                out.insert(rel, Some(std::fs::read(&path).unwrap()));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

/// Files only, under `dir` (an empty folder a cut leaves is no file).
fn files_under(dir: &Path) -> Vec<PathBuf> {
    if !dir.exists() {
        return Vec::new();
    }
    snapshot(dir)
        .into_iter()
        .filter_map(|(path, bytes)| bytes.map(|_| path))
        .collect()
}

/// A run after `run` changes nothing on disk and names none of `dests`.
fn second_run_changes_nothing(source: &DirSource, root: &Path, dests: &[&str], context: &str) {
    let before = snapshot(root);
    let report = run(source, root).unwrap_or_else(|e| panic!("{context}: {e}"));
    assert_eq!(snapshot(root), before, "{context}: the second run wrote");
    for dest in dests {
        assert!(
            !is_named(&report, dest),
            "{context}: {dest} named again: {report:?}"
        );
    }
}

/// A file already in place with the shipped bytes is recorded as found,
/// and dropping its part keeps it and names it once. Without the mark the
/// drop deleted it.
#[test]
fn a_file_that_was_already_there_stays_when_its_part_is_dropped() {
    let (_assets, source) = assets("one\n", "two\n");
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("found");
    project(&root, "4.4.0", Some(SKILL));
    write(&root, ONE, "one\n");
    write(&root, TWO, "two\n");

    let report = run(&source, &root).unwrap();
    for dest in [ONE, TWO] {
        assert!(
            named(&report, dest).contains(FOUND_NOTE),
            "{dest}: {report:?}"
        );
    }
    let record = installed(&root);
    assert!(record.is_preexisting(ONE) && record.is_preexisting(TWO));
    assert!(!record.is_preexisting(THREE) && !record.is_preexisting(KEEP));

    // A later run keeps the mark and does not name the files again.
    let report = run(&source, &root).unwrap();
    assert!(!named(&report, ONE).contains(FOUND_NOTE), "{report:?}");
    assert!(installed(&root).is_preexisting(ONE));

    set_ui(&root, None);
    let report = run(&source, &root).unwrap();
    assert_eq!(read(&root, ONE), "one\n");
    assert_eq!(read(&root, TWO), "two\n");
    for dest in [ONE, TWO] {
        assert!(
            named(&report, dest).contains(KEPT_PREEXISTING_ORPHAN),
            "{dest}: {report:?}"
        );
    }
    // The file update wrote itself still goes.
    assert!(!root.join(THREE).exists());
    let record = installed(&root);
    for dest in [ONE, TWO, THREE] {
        assert!(!record.files.contains_key(dest), "{dest} still recorded");
    }
    assert!(record.preexisting.is_empty());
    second_run_changes_nothing(&source, &root, &[ONE, TWO, THREE], "after the drop");
}

/// An install stopped before any write, between any two writes, or before
/// the manifest and state are saved, is finished by the next run when the
/// part stays and cleaned by it when the part goes, and a run after that
/// changes nothing. Before the repair a file written before the cut had no
/// record, so dropping the part left it behind.
#[test]
fn an_install_cut_off_at_any_write_ends_clean_whether_the_part_stays_or_goes() {
    let (_assets, source) = assets("one\n", "two\n");
    let dir = tempfile::tempdir().unwrap();
    let probe = dir.path().join("probe");
    project(&probe, "4.4.0", Some(SKILL));
    interruption::arm(None);
    run(&source, &probe).unwrap();
    let writes = interruption::completed();
    let position = |dest: &str| {
        writes
            .iter()
            .position(|(path, _)| path.ends_with(dest))
            .unwrap_or_else(|| panic!("the install writes {dest}"))
    };
    // The points the cut must cover: before the first part file, between
    // the part files, and after the last one before the records.
    let first = position(ONE).min(position(TWO)).min(position(THREE));
    let manifest = writes
        .iter()
        .rposition(|(path, _)| path.ends_with(".codeflow/manifest.json"))
        .expect("the install saves the manifest");
    assert!(first < manifest, "{writes:?}");

    for stop in 0..writes.len() {
        for keep in [true, false] {
            let context = format!("stop {stop}, part kept {keep}");
            let root = dir.path().join(format!("stop-{stop}-{keep}"));
            project(&root, "4.4.0", Some(SKILL));
            interruption::arm(Some(stop));
            let cut = run(&source, &root);
            interruption::arm(None);
            assert!(cut.is_err(), "{context}: the run was not cut");
            if !keep {
                set_ui(&root, None);
            }
            let report = run(&source, &root).unwrap_or_else(|e| panic!("{context}: {e}"));
            assert!(!report.has_conflicts(), "{context}: {report:?}");
            let record = installed(&root);
            for (dest, shipped) in [(ONE, "one\n"), (TWO, "two\n"), (THREE, "three\n")] {
                if keep {
                    assert_eq!(read(&root, dest), shipped, "{context}: {dest}");
                    assert!(
                        record.files.contains_key(dest),
                        "{context}: {dest} unrecorded"
                    );
                } else {
                    assert!(
                        !record.files.contains_key(dest),
                        "{context}: {dest} recorded"
                    );
                }
                assert!(
                    !root.join(format!("{dest}.new")).exists(),
                    "{context}: {dest}.new"
                );
            }
            if !keep {
                assert_eq!(
                    files_under(&root.join("ui")),
                    Vec::<PathBuf>::new(),
                    "{context}"
                );
            }
            assert!(
                record.preexisting.is_empty(),
                "{context}: {:?}",
                record.preexisting
            );
            assert_eq!(read(&root, KEEP), "keep\n", "{context}");
            if keep {
                // A kept part's files are listed as unchanged on every run,
                // like every managed file; they gain no note and no change.
                let before = snapshot(&root);
                let again = run(&source, &root).unwrap_or_else(|e| panic!("{context}: {e}"));
                assert_eq!(snapshot(&root), before, "{context}: the second run wrote");
                for dest in [ONE, TWO, THREE] {
                    assert!(
                        again
                            .files
                            .iter()
                            .filter(|file| file.dest.as_str() == dest)
                            .all(|file| matches!(file.action, Action::Unchanged)
                                && file.notes.is_empty()),
                        "{context}: {dest} named again: {again:?}"
                    );
                }
            } else {
                second_run_changes_nothing(&source, &root, &[ONE, TWO, THREE], &context);
            }
        }
    }
}

/// A changed file with an open `.new` proposal can be dropped: the file and
/// the proposal stay, the pending record goes, and the output names both
/// once. While the part stays, the open proposal still stops the update.
#[test]
fn a_changed_file_with_an_open_proposal_can_be_dropped() {
    let (_v1, first) = assets("one\n", "two\n");
    let (_v2, second) = assets("one v2\n", "two v2\n");
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("proposal");
    project(&root, "4.4.0", Some(SKILL));
    run(&first, &root).unwrap();
    write(&root, ONE, "mine\n");
    write(&root, TWO, "mine two\n");

    let report = run(&second, &root).unwrap();
    assert!(report.has_conflicts(), "{report:?}");
    let pending = |dest: &str| root.join(format!(".codeflow/.pending-update/{dest}.json"));
    for dest in [ONE, TWO] {
        assert!(root.join(format!("{dest}.new")).is_file(), "{dest}.new");
        assert!(pending(dest).is_file(), "{dest} pending record");
    }
    // Every other case keeps the stop on an open proposal.
    assert!(run(&second, &root).is_err());

    set_ui(&root, None);
    let report = run(&second, &root).unwrap();
    assert!(!report.has_conflicts(), "{report:?}");
    assert_eq!(read(&root, ONE), "mine\n");
    assert_eq!(read(&root, TWO), "mine two\n");
    for dest in [ONE, TWO] {
        let proposal = format!("{dest}.new");
        assert!(root.join(&proposal).is_file(), "{proposal} must stay");
        assert!(!pending(dest).exists(), "{dest} pending record must go");
        let notes = named(&report, dest);
        assert!(
            notes.contains(&proposal) && notes.contains("stay"),
            "{dest}: {notes}"
        );
    }
    assert!(
        !root.join(THREE).exists(),
        "the unchanged file update wrote goes"
    );
    let record = installed(&root);
    for dest in [ONE, TWO, THREE] {
        assert!(!record.files.contains_key(dest), "{dest} still recorded");
    }
    second_run_changes_nothing(&second, &root, &[ONE, TWO, THREE], "after the drop");
}

/// A folder in place of a dropped file, a link in place of one, and a file
/// update may not delete each stay, are named once, and do not stop the
/// update. Before the repair the folder failed the whole update.
#[cfg(unix)]
#[test]
fn a_folder_a_link_and_a_locked_file_stay_and_are_named_once() {
    use std::os::unix::fs::PermissionsExt;
    let (_assets, source) = assets("one\n", "two\n");
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("in-the-way");
    project(&root, "4.4.0", Some(SKILL));
    run(&source, &root).unwrap();

    std::fs::remove_file(root.join(ONE)).unwrap();
    write(&root, &format!("{ONE}/inside.txt"), "the project's\n");
    let outside = dir.path().join("outside.md");
    std::fs::write(&outside, "three\n").unwrap();
    std::fs::remove_file(root.join(THREE)).unwrap();
    std::os::unix::fs::symlink(&outside, root.join(THREE)).unwrap();
    let locked = root.join("ui/deep");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
    // A user who may write anyway (root) cannot test the refused delete.
    let enforced = std::fs::write(locked.join("probe"), "").is_err();

    set_ui(&root, None);
    let report = run(&source, &root);
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    let report = report.unwrap();

    assert_eq!(read(&root, &format!("{ONE}/inside.txt")), "the project's\n");
    assert!(
        named(&report, ONE).contains(KEPT_NOT_A_FILE_ORPHAN),
        "{report:?}"
    );
    assert!(std::fs::symlink_metadata(root.join(THREE))
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "three\n");
    assert!(is_named(&report, THREE), "{report:?}");
    if enforced {
        assert_eq!(read(&root, TWO), "two\n");
        assert!(
            named(&report, TWO).contains("could not delete"),
            "{report:?}"
        );
    }
    let record = installed(&root);
    for dest in [ONE, TWO, THREE] {
        assert!(!record.files.contains_key(dest), "{dest} still recorded");
    }
    second_run_changes_nothing(&source, &root, &[ONE, TWO, THREE], "after the drop");
}

/// A manifest without the mark (every manifest before 4.4.0) reads as
/// today: its files count as written by update and go when no longer
/// shipped. A manifest with no found file carries no new key, and one with
/// the mark still reads in the shape 4.3.1 knows, which ignores the key.
#[test]
fn a_manifest_without_the_mark_reads_as_before_and_the_mark_is_ignored_by_older_readers() {
    #[derive(serde::Deserialize)]
    #[allow(dead_code)]
    struct OldFile {
        src: String,
        sha256: String,
        #[serde(default)]
        exec: bool,
    }
    #[derive(serde::Deserialize)]
    #[allow(dead_code)]
    struct OldManifest {
        schema_version: u32,
        scaffold_version: String,
        files: BTreeMap<String, OldFile>,
    }

    let (_assets, source) = assets("one\n", "two\n");
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("old");
    project(&root, "4.4.0", Some(SKILL));
    run(&source, &root).unwrap();
    let text = read(&root, ".codeflow/manifest.json");
    assert!(!text.contains("preexisting"), "{text}");
    set_ui(&root, None);
    run(&source, &root).unwrap();
    for dest in [ONE, TWO, THREE] {
        assert!(
            !root.join(dest).exists(),
            "{dest} written by update must go"
        );
    }

    let mut marked = installed(&root);
    marked.preexisting.insert(ONE.to_string());
    let text = marked.text().unwrap();
    assert!(text.contains("\"preexisting\""), "{text}");
    let old: OldManifest = serde_json::from_str(&text).expect("the 4.3.1 shape reads it");
    assert_eq!(old.schema_version, marked.schema_version);
}

fn policy(root: &Path, pr_one_task: Option<&str>) {
    let git = pr_one_task.map_or_else(String::new, |level| format!("\"pr_one_task\":\"{level}\""));
    write(
        root,
        POLICY,
        &format!("{{\"schema_version\":1,\"git\":{{{git}}}}}\n"),
    );
}

/// `git.pr_one_task` keeps its 4.3.1 standing notes on update: a project
/// with `"pr_one_task": "block"` keeps blocking and sees the `--lighter-rules`
/// note (never an "only warns since 4.4.0" notice), `"pr_one_task": "warn"`
/// omits `git.pr_one_task` from both the refusing and unset rule lists, and
/// omitting `pr_one_task` keeps `warn` and shows the opt-in `"pr_one_task": "block"` line.
#[test]
fn update_keeps_pr_one_task_standing_notes_without_softening_block() {
    const STANDING_431_SENTENCE: &str =
        "Add commit_length and pr_one_task only when every binary you run and pin is 4.3.0 or later";
    let (_assets, source) = assets("one\n", "two\n");
    let dir = tempfile::tempdir().unwrap();
    for (level, expected_snippet) in [
        (Some("block"), "git.pr_one_task"),
        (Some("warn"), ""),
        (None, "\"pr_one_task\": \"block\""),
    ] {
        // Windows allows no quotes in a folder name, so not `{level:?}`.
        let root = dir
            .path()
            .join(format!("policy-{}", level.unwrap_or("unset")));
        project(&root, "4.3.0", None);
        policy(&root, level);
        let report = run(&source, &root).unwrap();
        let all: String = report
            .notes
            .iter()
            .map(Shown::as_str)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!all.contains("only warns since 4.4.0"), "{level:?}: {all}");
        if expected_snippet.is_empty() {
            let without_standing = all.replace(STANDING_431_SENTENCE, "");
            assert!(
                !without_standing.contains("pr_one_task"),
                "{level:?}: {all}"
            );
        } else {
            assert!(all.contains(expected_snippet), "{level:?}: {all}");
        }
    }
}

/// An update on an existing project whose `.codeflow/policy.json` is absent
/// omits init-only keys (`git.pr_one_task`) in both the live write and
/// `update --plan`, keeping `git.pr_one_task = "block"` for fresh `init` only.
#[test]
fn update_and_plan_without_policy_file_omit_init_only_keys() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("base");
    std::fs::create_dir_all(&base).unwrap();
    std::fs::write(
        base.join("scaffold-manifest.toml"),
        "schema_version = 1\n\n[[entry]]\nsrc = \"policy.json\"\ndest = \".codeflow/policy.json\"\nownership = \"user-owned\"\ntiers = [\"minimal\"]\n",
    )
    .unwrap();
    std::fs::write(
        base.join("policy.json"),
        "{\n  \"schema_version\": 1,\n  \"git\": {\n    \"commit_format\": \"block\",\n    \"pr_one_task\": \"block\"\n  }\n}\n",
    )
    .unwrap();
    let source = DirSource::new(dir.path());

    let root = dir.path().join("project");
    project(&root, "4.3.1", None);
    assert!(!root.join(POLICY).exists());

    let planned = super::plan::plan(&source, &root, "4.4.0").unwrap();
    assert!(
        planned
            .paths
            .iter()
            .any(|p| p.path == POLICY && p.action == super::plan::PlanAction::Add),
        "{planned:?}"
    );
    assert!(!root.join(POLICY).exists(), "plan must not write policy");

    let report = run(&source, &root).unwrap();
    assert!(
        report
            .files
            .iter()
            .any(|f| f.dest == POLICY && f.action == Action::Added),
        "{report:?}"
    );
    let written = read(&root, POLICY);
    let parsed: serde_json::Value = serde_json::from_str(&written).unwrap();
    assert_eq!(parsed["git"]["commit_format"], "block", "{written}");
    assert!(
        parsed["git"].get("pr_one_task").is_none(),
        "update without policy must omit init-only git.pr_one_task: {written}"
    );

    // After the update ran, planning again sees zero change to `.codeflow/policy.json`,
    // proving the plan and live update compute the exact same stripped bytes.
    let replanned = super::plan::plan(&source, &root, "4.4.0").unwrap();
    assert!(
        !replanned.paths.iter().any(|p| p.path == POLICY),
        "plan after update must match live stripped policy: {replanned:?}"
    );
}

/// When an existing `.codeflow/policy.json` and its recorded baseline both
/// omit the entire `git` parent object, `codeflow update` inserts `git`
/// without any init-only keys (`git.pr_one_task`).
#[test]
fn update_without_git_object_omits_init_only_keys() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("base");
    std::fs::create_dir_all(&base).unwrap();
    std::fs::write(
        base.join("scaffold-manifest.toml"),
        "schema_version = 1\n\n[[entry]]\nsrc = \"policy.json\"\ndest = \".codeflow/policy.json\"\nownership = \"user-owned\"\ntiers = [\"minimal\"]\n",
    )
    .unwrap();
    std::fs::write(
        base.join("policy.json"),
        "{\n  \"schema_version\": 1,\n  \"git\": {\n    \"commit_format\": \"block\",\n    \"pr_one_task\": \"block\"\n  }\n}\n",
    )
    .unwrap();
    let source = DirSource::new(dir.path());

    let root = dir.path().join("project");
    project(&root, "4.3.1", None);
    let minimal = "{\n  \"schema_version\": 1\n}\n";
    write(&root, POLICY, minimal);
    write(&root, &format!(".codeflow/.baseline/{POLICY}"), minimal);

    let planned = super::plan::plan(&source, &root, "4.4.0").unwrap();
    assert!(
        planned
            .paths
            .iter()
            .any(|p| p.path == POLICY && p.action == super::plan::PlanAction::Change),
        "{planned:?}"
    );

    let report = run(&source, &root).unwrap();
    assert!(
        report
            .files
            .iter()
            .any(|f| f.dest == POLICY && f.action == Action::KeysAdded),
        "{report:?}"
    );
    let written = read(&root, POLICY);
    let parsed: serde_json::Value = serde_json::from_str(&written).unwrap();
    assert_eq!(parsed["git"]["commit_format"], "block", "{written}");
    assert!(
        parsed["git"].get("pr_one_task").is_none(),
        "missing git parent object must omit init-only git.pr_one_task: {written}"
    );
}
