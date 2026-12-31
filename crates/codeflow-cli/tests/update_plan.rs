//! `codeflow update --plan`: it lists what the update after it does, and it
//! writes nothing. The binary under test is the one Cargo built, with its
//! embedded files; the project is made to look like one of an earlier
//! release.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use codeflow_core::scaffold::sha256_hex;

const VERSION: &str = env!("CARGO_PKG_VERSION");
/// An agent description an earlier release shipped and this one does not.
const RETIRED: &str = ".claude/agents/cf-retired-reviewer.md";
const RETIRED_CHANGED: &str = ".claude/agents/cf-retired-and-changed.md";
const REVIEWER: &str = ".claude/agents/cf-reviewer.md";
const WRITING: &str = ".codeflow/rules/writing.md";
const WORKTREES: &str = ".codeflow/rules/worktrees.md";
/// The update's own lock, which the scaffolded `.gitignore` names.
const LOCK: &str = ".codeflow/.docs-portal.lock";

struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        let home = temp.path().join("home");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        let fixture = Self {
            _temp: temp,
            root,
            home,
        };
        fixture.ok(&["init", "--yes", "--standard"]);
        fixture
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_codeflow"));
        command
            .args(args)
            .current_dir(&self.root)
            .env("CODEFLOW_HOME", &self.home)
            .env("HOME", &self.home)
            .env("XDG_STATE_HOME", self.home.join("state"))
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE");
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().expect("codeflow runs")
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = self.run(args);
        assert!(out.status.success(), "{args:?}: {}", text(&out));
        String::from_utf8(out.stdout).unwrap()
    }

    fn write(&self, path: &str, content: &str) {
        let path = self.root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    fn json(&self, path: &str) -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(self.root.join(path)).unwrap()).unwrap()
    }

    /// Records `shipped` as what the earlier release installed at `path`.
    fn shipped_before(&self, path: &str, shipped: &str) {
        self.write(path, shipped);
        self.write(&format!(".codeflow/.baseline/{path}"), shipped);
        let mut manifest = self.json(".codeflow/manifest.json");
        manifest["files"][path] = serde_json::json!({
            "src": "earlier", "ownership": "managed", "sha256": sha256_hex(shipped.as_bytes())
        });
        self.write(".codeflow/manifest.json", &manifest.to_string());
    }

    /// Makes the project one of 4.1.0 with a file of each kind: unmodified,
    /// changed with a conflict, missing, and two no longer shipped.
    fn earlier_release(&self) {
        self.shipped_before(REVIEWER, "the earlier reviewer\n");
        self.shipped_before(WRITING, "the earlier rule\n");
        self.write(WRITING, "the project's own rule\n");
        self.shipped_before(RETIRED, "retired\n");
        self.shipped_before(RETIRED_CHANGED, "retired\n");
        self.write(RETIRED_CHANGED, "the project's own text\n");
        std::fs::remove_file(self.root.join(WORKTREES)).unwrap();
        let state = std::fs::read_to_string(self.root.join(".codeflow/project.toml")).unwrap();
        let state = state.replace(
            &format!("scaffold_version = \"{VERSION}\""),
            "scaffold_version = \"4.1.0\"",
        );
        assert!(state.contains("4.1.0"), "{state}");
        self.write(".codeflow/project.toml", &state);
    }

    /// Adopts a portal at `guide` that an earlier starter wrote: one file
    /// changed since, one is retired.
    fn earlier_portal(&self) {
        self.ok(&["portal", "setup", "--path", "guide"]);
        let mut state = self.json(".codeflow/docs-portal.json");
        let old = "earlier starter content\n";
        for file in [".node-version", "retired.txt"] {
            self.write(&format!("guide/{file}"), old);
            state["files"][file] = serde_json::json!({
                "ownership": "managed", "pristine_sha256": sha256_hex(old.as_bytes())
            });
        }
        self.write(".codeflow/docs-portal.json", &state.to_string());
    }

    fn plan(&self) -> Plan {
        Plan::parse(&self.ok(&["update", "--plan", "--json"]))
    }
}

#[derive(Debug)]
struct Plan {
    schema_version: u64,
    from: String,
    to: String,
    paths: Vec<Planned>,
    counts: BTreeMap<String, usize>,
}

#[derive(Debug)]
struct Planned {
    path: String,
    action: String,
    group: String,
    reason: Option<String>,
}

impl Plan {
    fn parse(json: &str) -> Self {
        let plan: serde_json::Value = serde_json::from_str(json).unwrap();
        let text = |value: &serde_json::Value| value.as_str().unwrap().to_string();
        Self {
            schema_version: plan["schema_version"].as_u64().unwrap(),
            from: text(&plan["from"]),
            to: text(&plan["to"]),
            paths: plan["paths"]
                .as_array()
                .unwrap()
                .iter()
                .map(|planned| Planned {
                    path: text(&planned["path"]),
                    action: text(&planned["action"]),
                    group: text(&planned["group"]),
                    reason: planned.get("reason").map(text),
                })
                .collect(),
            counts: plan["counts"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(name, count)| {
                    let count = usize::try_from(count.as_u64().unwrap()).unwrap();
                    (name.clone(), count)
                })
                .collect(),
        }
    }

    fn action(&self, path: &str) -> Option<&str> {
        self.paths
            .iter()
            .find(|planned| planned.path == path)
            .map(|planned| planned.action.as_str())
    }
}

fn text(out: &Output) -> String {
    format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// Everything below `root`: the content, the permissions and the time of
/// the last change of each file and folder.
type Tree = BTreeMap<PathBuf, (Option<Vec<u8>>, std::fs::Permissions, std::time::SystemTime)>;

fn tree(root: &Path) -> Tree {
    fn visit(path: &Path, tree: &mut Tree) {
        let metadata = std::fs::symlink_metadata(path).unwrap();
        let mut content = None;
        if metadata.is_dir() {
            for entry in std::fs::read_dir(path).unwrap() {
                visit(&entry.unwrap().path(), tree);
            }
        } else if metadata.is_file() {
            content = Some(std::fs::read(path).unwrap());
        }
        let seen = (
            content,
            metadata.permissions(),
            metadata.modified().unwrap(),
        );
        tree.insert(path.to_path_buf(), seen);
    }
    let mut tree = Tree::new();
    visit(root, &mut tree);
    tree
}

/// The files of the project outside `.git`, by path with `/`.
fn files(root: &Path) -> BTreeMap<String, Vec<u8>> {
    tree(root)
        .into_iter()
        .filter_map(|(path, (content, ..))| {
            let path = path.strip_prefix(root).unwrap().to_str().unwrap();
            Some((path.replace('\\', "/"), content?))
        })
        .filter(|(path, _)| !path.starts_with(".git/") && path != LOCK)
        .collect()
}

/// Plans, updates, and compares the plan with the files that differ.
fn assert_plan_is_what_the_update_does(fixture: &Fixture, exit: i32) -> Plan {
    let plan = fixture.plan();
    let before = files(&fixture.root);
    let out = fixture.run(&["update"]);
    assert_eq!(out.status.code(), Some(exit), "{}", text(&out));
    let after = files(&fixture.root);
    let mut changed = BTreeMap::new();
    for path in before.keys().chain(after.keys()) {
        let action = match (before.get(path), after.get(path)) {
            (None, _) => "add",
            (_, None) => "delete",
            (old, new) if old != new => "change",
            _ => continue,
        };
        changed.insert(path.as_str(), action);
    }
    let planned: BTreeMap<&str, &str> = plan
        .paths
        .iter()
        .filter(|planned| planned.action != "kept")
        .map(|planned| (planned.path.as_str(), planned.action.as_str()))
        .collect();
    assert_eq!(planned, changed);
    plan
}

#[test]
fn the_plan_lists_exactly_what_the_update_does() {
    let fixture = Fixture::new();
    fixture.earlier_release();
    // The conflict makes the update exit 2; the plan before it succeeds.
    let plan = assert_plan_is_what_the_update_does(&fixture, 2);
    assert_eq!(plan.schema_version, 1);
    assert_eq!((plan.from.as_str(), plan.to.as_str()), ("4.1.0", VERSION));
    for (path, action) in [
        (REVIEWER, "change"),
        (WORKTREES, "add"),
        (RETIRED, "delete"),
        (RETIRED_CHANGED, "kept"),
        (WRITING, "kept"),
        (".codeflow/rules/writing.md.new", "add"),
        (".codeflow/manifest.json", "change"),
        (".codeflow/project.toml", "change"),
    ] {
        assert_eq!(plan.action(path), Some(action), "{path}: {plan:?}");
    }
    for planned in &plan.paths {
        let record = planned.path == ".codeflow/manifest.json"
            || planned.path == ".codeflow/project.toml"
            || planned.path.starts_with(".codeflow/.baseline/")
            || planned.path.starts_with(".codeflow/.pending-update/");
        assert_eq!(planned.group == "codeflow", record, "{planned:?}");
        assert!(
            planned.reason.is_some() || !["kept"].contains(&planned.action.as_str()),
            "{planned:?}"
        );
    }
}

#[test]
fn a_second_update_has_nothing_to_plan() {
    let fixture = Fixture::new();
    fixture.ok(&["update"]);
    let plan = assert_plan_is_what_the_update_does(&fixture, 0);
    assert!(plan.paths.is_empty(), "{plan:?}");
    assert!(plan.counts["unchanged"] > 0, "{plan:?}");
}

#[test]
fn the_plan_covers_an_adopted_portal() {
    let fixture = Fixture::new();
    fixture.earlier_portal();
    let plan = assert_plan_is_what_the_update_does(&fixture, 0);
    assert_eq!(plan.action("guide/.node-version"), Some("change"));
    assert_eq!(plan.action("guide/retired.txt"), Some("delete"));
    assert_eq!(plan.action(".codeflow/docs-portal.json"), Some("change"));
}

#[test]
fn a_changed_portal_file_is_kept_and_stops_the_portal_part() {
    let fixture = Fixture::new();
    fixture.earlier_portal();
    fixture.write("guide/.node-version", "the project's own\n");
    let plan = assert_plan_is_what_the_update_does(&fixture, 2);
    assert_eq!(plan.action("guide/.node-version"), Some("kept"));
    assert_eq!(plan.action("guide/retired.txt"), None);
}

#[test]
fn an_interrupted_portal_update_refuses_the_plan() {
    let fixture = Fixture::new();
    fixture.earlier_portal();
    std::fs::create_dir(fixture.root.join(".codeflow/.docs-portal-transaction")).unwrap();
    let out = fixture.run(&["update", "--plan", "--json"]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    assert!(out.stdout.is_empty(), "{}", text(&out));
    assert!(text(&out).contains("--portal-only"), "{}", text(&out));
}

#[test]
fn the_plan_writes_nothing_in_the_project_or_the_home() {
    for portal in [false, true] {
        let fixture = Fixture::new();
        if portal {
            fixture.earlier_portal();
        }
        fixture.earlier_release();
        let folder = fixture.root.parent().unwrap();
        let before = tree(folder);
        fixture.ok(&["update", "--plan"]);
        fixture.ok(&["update", "--plan", "--json", "--to", VERSION]);
        let after = tree(folder);
        for path in before.keys().chain(after.keys()) {
            assert_eq!(before.get(path), after.get(path), "{}", path.display());
        }
    }
}

#[cfg(unix)]
#[test]
fn a_read_only_project_gets_the_same_plan() {
    use std::os::unix::fs::PermissionsExt;

    /// Gives the folders their permissions back, also when a check fails.
    struct Restore(Vec<(PathBuf, std::fs::Permissions)>);
    impl Drop for Restore {
        fn drop(&mut self) {
            for (path, permissions) in &self.0 {
                let _ = std::fs::set_permissions(path, permissions.clone());
            }
        }
    }

    let fixture = Fixture::new();
    fixture.earlier_portal();
    fixture.earlier_release();
    let plan = fixture.ok(&["update", "--plan"]);
    let folders = tree(fixture.root.parent().unwrap())
        .into_iter()
        .filter(|(_, (content, ..))| content.is_none())
        .map(|(path, (_, permissions, _))| (path, permissions))
        .collect();
    let folders = Restore(folders);
    for (path, _) in &folders.0 {
        if path.is_dir() {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o555)).unwrap();
        }
    }
    assert!(
        std::fs::write(fixture.root.join(".claude/control"), "").is_err(),
        "the project is still writable"
    );
    assert_eq!(fixture.ok(&["update", "--plan"]), plan);
}

#[test]
fn both_forms_name_the_same_paths_and_the_counts_come_last() {
    let fixture = Fixture::new();
    fixture.earlier_release();
    let plan = fixture.plan();
    let shown = fixture.ok(&["update", "--plan"]);
    let listed: Vec<(&str, &str)> = shown
        .lines()
        .filter_map(|line| line.strip_prefix("  "))
        .map(|line| {
            let (action, rest) = line.split_once(' ').unwrap();
            (action, rest.trim_start().split("  (").next().unwrap())
        })
        .collect();
    let planned: Vec<(&str, &str)> = plan
        .paths
        .iter()
        .map(|planned| (planned.action.as_str(), planned.path.as_str()))
        .collect();
    assert_eq!(listed, planned);
    let counts = ["add", "change", "delete", "kept", "unchanged", "ignored"]
        .map(|name| format!("{} {name}", plan.counts[name]))
        .join(", ");
    assert_eq!(shown.lines().last(), Some(counts.as_str()));
    for name in ["add", "change", "delete", "kept"] {
        let listed = planned.iter().filter(|(action, _)| *action == name).count();
        assert_eq!(plan.counts[name], listed, "{name}");
    }
}

/// Network programs that only leave a mark when they run.
#[cfg(unix)]
fn network_traps(fixture: &Fixture) -> (PathBuf, PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let folder = fixture.home.join("traps");
    let mark = fixture.home.join("network-used");
    std::fs::create_dir(&folder).unwrap();
    for name in ["curl", "wget", "git", "gh", "ssh"] {
        let program = folder.join(name);
        std::fs::write(&program, format!("#!/bin/sh\n: > '{}'\n", mark.display())).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    (folder, mark)
}

#[cfg(unix)]
#[test]
fn another_version_names_the_binary_to_use_and_downloads_nothing() {
    let fixture = Fixture::new();
    let (traps, mark) = network_traps(&fixture);
    for (version, way) in [
        ("99.0.0", "use the codeflow 99.0.0 binary"),
        ("4.2.0", "use the codeflow binary of 4.4.0 or later"),
        ("latest-one", "--to does not read as MAJOR.MINOR.PATCH"),
    ] {
        for form in [&["--plan"][..], &["--plan", "--json"]] {
            let args = [&["update"], form, &["--to", version]].concat();
            let out = fixture.command(&args).env("PATH", &traps).output().unwrap();
            assert_eq!(out.status.code(), Some(1), "{}", text(&out));
            assert!(out.stdout.is_empty(), "{}", text(&out));
            let error = String::from_utf8(out.stderr).unwrap();
            assert!(error.contains(way), "{error}");
            assert_eq!(error.lines().count(), 1, "{error}");
            if version != "latest-one" {
                assert!(error.contains(&format!("this binary is {VERSION}")));
            }
        }
    }
    assert!(!mark.exists(), "a network program ran");
}

#[test]
fn a_folder_without_codeflow_and_a_newer_project_are_refused_as_by_the_update() {
    let fixture = Fixture::new();
    let state = std::fs::read_to_string(fixture.root.join(".codeflow/project.toml")).unwrap();
    fixture.write(".codeflow/project.toml", &state.replace(VERSION, "99.0.0"));
    let out = fixture.run(&["update", "--plan"]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    assert!(text(&out).contains("install the pinned version 99.0.0"));

    std::fs::remove_file(fixture.root.join(".codeflow/project.toml")).unwrap();
    let out = fixture.run(&["update", "--plan"]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    assert!(text(&out).contains("codeflow init"), "{}", text(&out));
}

#[test]
fn the_options_refuse_every_other_use() {
    let fixture = Fixture::new();
    let before = files(&fixture.root);
    for args in [
        &["--plan", "--force"][..],
        &["--plan", "--diff", "out.diff"],
        &["--plan", "--pin", "4.4.0"],
        &["--plan", "--portal-only"],
        &["--plan", "--lighter-rules"],
        &["--to", VERSION],
        &["--json"],
    ] {
        let out = fixture.run(&[&["update"], args].concat());
        assert_eq!(out.status.code(), Some(2), "{args:?}: {}", text(&out));
        assert!(out.stdout.is_empty(), "{args:?}: {}", text(&out));
    }
    assert_eq!(files(&fixture.root), before);
}
