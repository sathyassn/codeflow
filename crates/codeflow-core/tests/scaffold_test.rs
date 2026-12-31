//! Integration tests for the scaffold engine — the trust gate.
//!
//! Everything runs in tempdirs against fixture asset trees (`DirSource`),
//! with git config isolated from the host machine.

use std::path::{Path, PathBuf};
use std::process::Command;

use codeflow_core::scaffold::{
    self, Action, DirSource, InitAnswers, InitOptions, Report, Tier, UpdateOptions,
};

// --- fixtures ---------------------------------------------------------------

#[path = "support/git_isolation.rs"]
mod git_isolation;
use git_isolation::isolate_git;

const MANIFEST: &str = r#"
schema_version = 1

[[entry]]
src = "AGENTS.md.tmpl"
dest = "AGENTS.md"
ownership = "managed-region"
region = "markdown"
tiers = ["minimal", "standard", "full"]
template = true

[[entry]]
src = "gitignore"
dest = ".gitignore"
ownership = "managed-region"
region = "hash"
tiers = ["minimal", "standard", "full"]

[[entry]]
src = "policy.json"
dest = ".codeflow/policy.json"
ownership = "user-owned"
tiers = ["minimal", "standard", "full"]

[[entry]]
src = "git-hooks/pre-commit"
dest = ".codeflow/git-hooks/pre-commit"
ownership = "managed"
tiers = ["minimal", "standard", "full"]
exec = true

[[entry]]
src = "claude/workflows/develop.md"
dest = ".claude/workflows/develop.md"
ownership = "managed"
tiers = ["standard", "full"]

[[entry]]
src = "settings/default.json"
dest = ".claude/settings.json"
ownership = "managed-region"
region = "json"
tiers = ["standard", "full"]
preset = "default"

[[entry]]
src = "settings/acceptEdits.json"
dest = ".claude/settings.json"
ownership = "managed-region"
region = "json"
tiers = ["standard", "full"]
preset = "acceptEdits"

[[entry]]
src = "docs/product.md.tmpl"
dest = "docs/product.md"
ownership = "user-owned"
tiers = ["standard", "full"]
template = true

[[entry]]
src = "docs/decisions/ADR-0001-stack-choice.md.tmpl"
dest = "docs/decisions/ADR-0001-stack-choice.md"
ownership = "user-owned"
tiers = ["standard", "full"]
template = true

[[entry]]
src = "ci/codeflow-ci.yml"
dest = ".github/workflows/codeflow-ci.yml"
ownership = "managed"
tiers = ["standard", "full"]

[[entry]]
src = "pm/epic.md.tmpl"
dest = "project-management/templates/epic.md"
ownership = "managed"
tiers = ["full"]

# Deliberately never authored in the fixture: missing-asset grace.
[[entry]]
src = "claude/agents/cf-reviewer.md"
dest = ".claude/agents/cf-reviewer.md"
ownership = "managed"
tiers = ["standard", "full"]
"#;

const DEVELOP_V1: &str = "# develop workflow\n\nstep one\nstep two\nstep three\nstep four\nstep five\nstep six\nstep seven\nstep eight\n";
const DEVELOP_V2: &str = "# develop workflow\n\nstep one (improved)\nstep two\nstep three\nstep four (v2)\nstep five\nstep six\nstep seven\nstep eight\n";

/// Builds a fixture asset tree. `v2` flips the upstream content forward.
fn fixture_assets(v2: bool) -> (tempfile::TempDir, DirSource) {
    let dir = tempfile::tempdir().expect("assets tempdir");
    let base = dir.path().join("base");
    let write = |rel: &str, content: &str| {
        let path = base.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    };

    write("scaffold-manifest.toml", MANIFEST.trim_start());
    let rules = if v2 {
        "rules v2 for {{PROJECT_NAME}}\nextra rule"
    } else {
        "rules v1 for {{PROJECT_NAME}}"
    };
    write(
        "AGENTS.md.tmpl",
        &format!(
            "# {{{{PROJECT_NAME}}}} contract\n\nIntro outside markers.\n\n<!-- codeflow:managed:begin scaffold={{{{SCAFFOLD_VERSION}}}} -->\n{rules}\n<!-- codeflow:managed:end -->\n\nFooter outside markers.\n"
        ),
    );
    write("gitignore", ".env\n*.pem\n");
    let policy = if v2 {
        r#"{
  "schema_version": 2,
  "git": {
    "commit_to_protected": "block",
    "commit_format": "block",
    "secret_scan": "block",
    "test_gate_on_push": "block",
    "new_gate": "warn"
  },
  "recall": { "share": false }
}"#
    } else {
        r#"{
  "schema_version": 1,
  "git": {
    "commit_to_protected": "block",
    "commit_format": "block",
    "secret_scan": "block",
    "test_gate_on_push": "warn"
  }
}"#
    };
    write("policy.json", policy);
    write("git-hooks/pre-commit", "#!/bin/sh\nexit 0\n");
    write(
        "claude/workflows/develop.md",
        if v2 { DEVELOP_V2 } else { DEVELOP_V1 },
    );
    let settings = |mode: &str| {
        if v2 {
            format!(
                r#"{{
  "permissions": {{ "defaultMode": "{mode}", "deny": ["Read(**/.env)", "Read(**/*.pem)"] }},
  "hooks": {{
    "PreToolUse": [ {{"matcher": "Bash", "hooks": [{{"type": "command", "command": "codeflow hook git-guard"}}]}} ],
    "SessionStart": [ {{"hooks": [{{"type": "command", "command": "codeflow hook session-orient"}}]}} ]
  }},
  "sandbox": {{ "filesystem": {{ "allowRead": ["~/.claude/plugins/cache"] }} }}
}}"#
            )
        } else {
            format!(
                r#"{{
  "permissions": {{ "defaultMode": "{mode}", "deny": ["Read(**/.env)"] }},
  "hooks": {{
    "PreToolUse": [ {{"matcher": "Bash", "hooks": [{{"type": "command", "command": "codeflow hook git-guard"}}]}} ]
  }},
  "sandbox": {{ "filesystem": {{ "allowRead": ["~/.claude/plugins"] }} }}
}}"#
            )
        }
    };
    write("settings/default.json", &settings("default"));
    write("settings/acceptEdits.json", &settings("acceptEdits"));
    write(
        "docs/product.md.tmpl",
        "# {{PROJECT_NAME}}\n\n{{PROJECT_ONE_LINER}}\n\nstack: {{STACK}}\nareas: {{AREAS}}\npurpose: {{PRODUCT_PURPOSE}}\n",
    );
    write(
        "docs/decisions/ADR-0001-stack-choice.md.tmpl",
        "---\nid: ADR-0001\n---\n\n# Initial stack: {{STACK}}\n",
    );
    write("ci/codeflow-ci.yml", "name: codeflow-ci\non: [push]\n");
    write("pm/epic.md.tmpl", "# {{EPIC_ID}} - {{TITLE}}\n");

    let source = DirSource::new(dir.path());
    (dir, source)
}

/// Rewrites a fixture's `scaffold-manifest.toml` to drop the `[[entry]]` whose
/// `dest` matches — simulating an artifact removed or renamed upstream.
fn drop_manifest_entry(assets_dir: &Path, dest: &str) {
    let mpath = assets_dir.join("base/scaffold-manifest.toml");
    let text = std::fs::read_to_string(&mpath).unwrap();
    let marker = "[[entry]]";
    let head_end = text.find(marker).expect("manifest has entries");
    let needle = format!("dest = \"{dest}\"");
    let mut out = text[..head_end].to_string();
    for block in text[head_end..].split(marker) {
        if block.trim().is_empty() || block.contains(&needle) {
            continue;
        }
        out.push_str(marker);
        out.push_str(block);
    }
    std::fs::write(&mpath, out).unwrap();
}

fn opts(tier: Option<Tier>, version: &str) -> InitOptions {
    InitOptions {
        tier,
        force: false,
        binary_version: version.to_string(),
        answers: InitAnswers::default(),
    }
}

fn update_opts(version: &str) -> UpdateOptions {
    UpdateOptions {
        force: false,
        binary_version: version.to_string(),
        diff_out: None,
    }
}

/// `scaffold::update`, with the plan made right before it checked: the plan
/// writes nothing, it calls add, change and delete exactly the paths that
/// differ after the update, and it is refused exactly when the update is.
/// The plan does not cover `--force`.
fn checked_update(
    source: &dyn scaffold::AssetSource,
    root: &Path,
    opts: &UpdateOptions,
) -> Result<Report, scaffold::ScaffoldError> {
    use scaffold::update::plan::{plan, PlanAction};
    if opts.force {
        return scaffold::update(source, root, opts);
    }
    let before = snapshot_files(root);
    let planned = plan(source, root, &opts.binary_version);
    assert_eq!(snapshot_files(root), before, "the plan wrote a file");
    let result = scaffold::update(source, root, opts);
    let (plan, report) = match (planned, &result) {
        (Ok(plan), Ok(report)) => (plan, report),
        (Err(plan), Err(update)) => {
            let plan = plan.to_string().replace("update --plan", "update");
            assert_eq!(plan, update.to_string());
            return result;
        }
        (Ok(_), Err(error)) => panic!("planned an update that is refused: {error}"),
        (Err(error), Ok(_)) => panic!("refused the plan of an update that runs: {error}"),
    };
    let after = snapshot_files(root);
    let changed: Vec<(String, PlanAction)> = before
        .keys()
        .chain(after.keys())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .filter(|path| opts.diff_out.as_ref() != Some(&root.join(path)))
        .filter_map(|path| {
            let action = match (before.get(path), after.get(path)) {
                (None, _) => PlanAction::Add,
                (_, None) => PlanAction::Delete,
                (old, new) if old != new => PlanAction::Change,
                _ => return None,
            };
            Some((path.to_str().unwrap().replace('\\', "/"), action))
        })
        .collect();
    let (kept, mut listed): (Vec<_>, Vec<_>) = plan
        .paths
        .iter()
        .map(|path| (path.path.clone(), path.action))
        .partition(|(_, action)| *action == PlanAction::Kept);
    listed.sort_by(|a, b| Path::new(&a.0).cmp(Path::new(&b.0)));
    assert_eq!(listed, changed, "the plan and the update differ");
    for file in &report.files {
        if matches!(file.action, Action::KeptUserModified | Action::Conflicted) {
            assert!(
                kept.iter().any(|(path, _)| file.dest == path.as_str()),
                "{} is kept, and the plan does not say so",
                file.dest
            );
        }
    }
    result
}

fn git_output(root: &Path, args: &[&str]) -> std::process::Output {
    Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .expect("git runs")
}

/// Runs git in `root` and returns its trimmed stdout. A command that fails
/// fails the test, so one that ran against the wrong repository, or not at
/// all, is not read as empty output (issue 104).
fn git(root: &Path, args: &[&str]) -> String {
    let out = git_output(root, args);
    assert!(
        out.status.success(),
        "git {args:?} in {} failed: {}",
        root.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// The value of a git config `key`, or an empty string when it is unset
/// (`git config` exits 1 for an unset key; any other failure fails the test).
fn git_config(root: &Path, key: &str) -> String {
    let out = git_output(root, &["config", key]);
    if out.status.code() == Some(1) && out.stdout.is_empty() {
        return String::new();
    }
    git(root, &["config", key])
}

/// The fixture `git` helper reports a failed command, so a command that ran
/// against the wrong repository, or not at all, fails the test (issue 104).
/// A fixture reached through a link into a repository's folder still gets a
/// repository of its own (issue 104): its lexical parents hold no `.git`.
#[cfg(unix)]
#[test]
fn own_repository_judges_a_fixture_by_its_physical_path() {
    isolate_git();
    let repository = tempfile::tempdir().unwrap();
    git(repository.path(), &["init", "-q"]);
    let inside = repository.path().join("tmp");
    std::fs::create_dir(&inside).unwrap();
    let alias = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(&inside, alias.path().join("link")).unwrap();
    let fixture = alias.path().join("link/proj");
    std::fs::create_dir(&fixture).unwrap();
    git_isolation::own_repository(&fixture);
    assert!(
        fixture.join(".git").exists(),
        "the fixture has its own repository"
    );
}

#[test]
fn the_git_helper_returns_stdout_when_git_succeeds() {
    isolate_git();
    let (_dir, root) = project_dir();
    git(&root, &["init", "-q"]);
    assert_eq!(git(&root, &["rev-parse", "--is-inside-work-tree"]), "true");
}

#[test]
#[should_panic(expected = "git [\"rev-parse\", \"no-such-ref\"] in")]
fn the_git_helper_fails_the_test_when_git_fails() {
    isolate_git();
    let (_dir, root) = project_dir();
    git(&root, &["init", "-q"]);
    git(&root, &["rev-parse", "no-such-ref"]);
}

fn read(root: &Path, rel: &str) -> String {
    std::fs::read_to_string(root.join(rel)).unwrap_or_else(|e| panic!("read {rel}: {e}"))
}

fn action_of(report: &Report, dest: &str) -> Action {
    report
        .files
        .iter()
        .find(|f| f.dest == dest)
        .unwrap_or_else(|| {
            panic!(
                "no report entry for {dest}; have {:?}",
                report.files.iter().map(|f| &f.dest).collect::<Vec<_>>()
            )
        })
        .action
}

fn project_dir() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("project tempdir");
    let root = dir.path().join("proj");
    std::fs::create_dir(&root).unwrap();
    git_isolation::own_repository(&root);
    (dir, root)
}

// --- init -------------------------------------------------------------------

#[test]
fn fresh_init_empty_dir_bootstrap_grace() {
    isolate_git();
    let (_a, assets) = fixture_assets(false);
    let (_p, root) = project_dir();

    let report = scaffold::init(&assets, &root, &opts(None, "2.0.0")).unwrap();

    // Bootstrap grace: repo created, exactly one commit, made by init itself.
    assert_eq!(git(&root, &["rev-list", "--count", "HEAD"]), "1");
    let subject = git(&root, &["log", "-1", "--format=%s"]);
    assert_eq!(subject, "chore: scaffold codeflow standard tier");
    let body = git(&root, &["log", "-1", "--format=%B"]);
    assert!(!body.contains("Co-Authored-By"), "no AI attribution");

    // Policy is armed BEFORE the scaffold commit, so the committed state is
    // armed too — a later checkout of the protected branch (or a fresh clone)
    // must never resurrect a disarmed bootstrap state.
    let project_toml = read(&root, ".codeflow/project.toml");
    assert!(project_toml.contains("policy_armed = true"));
    let committed = git(&root, &["show", "HEAD:.codeflow/project.toml"]);
    assert!(
        committed.contains("policy_armed = true"),
        "the scaffold commit must carry the armed state"
    );
    assert!(project_toml.contains("tier = \"standard\""));
    assert!(project_toml.contains("scaffold_version = \"2.0.0\""));

    // Files, substitution, ownership records.
    let agents = read(&root, "AGENTS.md");
    assert!(agents.contains("# proj contract"));
    assert!(agents.contains("rules v1 for proj"));
    let product = read(&root, "docs/product.md");
    assert!(product.contains("# proj"));
    assert!(product.contains("stack: unset"));
    assert!(product.contains("areas: core"));
    assert!(
        product.contains("{{PRODUCT_PURPOSE}}"),
        "unknown placeholder survives"
    );
    assert!(root.join(".codeflow/manifest.json").exists());
    assert!(root.join(".codeflow/.baseline/AGENTS.md").exists());
    assert!(root.join(".claude/settings.json").exists());
    assert!(root
        .join("docs/decisions/ADR-0001-stack-choice.md")
        .exists());
    assert!(read(&root, ".codeflow/manifest.json").contains("ADR-0001-stack-choice.md"));

    // Hook wiring + exec bit.
    assert_eq!(
        git(&root, &["config", "core.hooksPath"]),
        ".codeflow/git-hooks"
    );
    assert!(project_toml.contains("git_hooks = \"wired\""));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(root.join(".codeflow/git-hooks/pre-commit"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o111, 0o111, "hook shim is executable");
    }

    // Missing asset: skipped + warned, init still succeeded.
    assert_eq!(
        action_of(&report, ".claude/agents/cf-reviewer.md"),
        Action::MissingAsset
    );
    assert!(report.warnings.iter().any(|w| w.contains("cf-reviewer")));
    assert_eq!(action_of(&report, "AGENTS.md"), Action::Created);
    assert_eq!(
        action_of(&report, ".github/workflows/codeflow-ci.yml"),
        Action::Created
    );
}

#[test]
fn fresh_init_leaves_clean_committable_tree() {
    // Regression: init must not leave a fresh adopter with a dirty,
    // un-committable tree. The scaffold commit has to capture project.toml's
    // FINAL policy_armed + git_hooks values — otherwise a post-commit re-store
    // flips git_hooks ("unwired" -> "wired") and leaves project.toml modified on
    // the just-armed protected branch, where the commit_to_protected gate then
    // refuses to let the adopter commit it.
    isolate_git();
    let (_a, assets) = fixture_assets(false);
    let (_p, root) = project_dir();

    scaffold::init(&assets, &root, &opts(None, "2.0.0")).unwrap();

    // Nothing left uncommitted or untracked after a fresh init.
    let status = git(&root, &["status", "--porcelain"]);
    assert!(
        status.is_empty(),
        "working tree not clean after init:\n{status}"
    );

    // The committed project.toml already carries the final wired + armed record,
    // so the working copy matches HEAD and a checkout/clone never resurrects a
    // stale value.
    let committed = git(&root, &["show", "HEAD:.codeflow/project.toml"]);
    assert!(committed.contains("policy_armed = true"), "{committed}");
    assert!(committed.contains("git_hooks = \"wired\""), "{committed}");
}

#[test]
fn brownfield_init_and_update_do_not_add_a_second_adr_0001() {
    isolate_git();
    let (_a, assets) = fixture_assets(false);
    let (_p, root) = project_dir();

    std::fs::create_dir_all(root.join("docs/decisions")).unwrap();
    std::fs::write(
        root.join("docs/decisions/ADR-0001-existing-boundary.md"),
        "---\nid: ADR-0001\n---\n\n# Existing boundary\n",
    )
    .unwrap();
    git(&root, &["init"]);
    git(&root, &["config", "user.name", "CodeFlow Test"]);
    git(&root, &["config", "user.email", "codeflow@example.invalid"]);
    git(
        &root,
        &["add", "docs/decisions/ADR-0001-existing-boundary.md"],
    );
    git(&root, &["commit", "-m", "docs: record existing boundary"]);

    let report = scaffold::init(&assets, &root, &opts(None, "2.0.0")).unwrap();
    assert_eq!(
        action_of(&report, "docs/decisions/ADR-0001-stack-choice.md"),
        Action::Skipped
    );
    assert!(!root
        .join("docs/decisions/ADR-0001-stack-choice.md")
        .exists());

    let installed = read(&root, ".codeflow/manifest.json");
    assert!(!installed.contains("ADR-0001-stack-choice.md"));

    let update = checked_update(&assets, &root, &update_opts("2.1.0")).unwrap();
    assert_eq!(
        action_of(&update, "docs/decisions/ADR-0001-stack-choice.md"),
        Action::Skipped
    );
    assert!(!root
        .join("docs/decisions/ADR-0001-stack-choice.md")
        .exists());
}

#[test]
fn init_minimal_tier_subset_enforces_full_policy() {
    isolate_git();
    let (_a, assets) = fixture_assets(false);
    let (_p, root) = project_dir();

    scaffold::init(&assets, &root, &opts(Some(Tier::Minimal), "2.0.0")).unwrap();

    assert!(root.join("AGENTS.md").exists());
    assert!(root.join(".gitignore").exists());
    assert!(root.join(".codeflow/git-hooks/pre-commit").exists());
    assert!(
        !root.join(".claude/settings.json").exists(),
        "standard-only"
    );
    assert!(!root.join("docs/product.md").exists(), "standard-only");
    assert!(!root.join("project-management").exists(), "full-only");

    // Minimal ships the SAME enforced policy.json as every other tier: git
    // discipline is armed from the first commit, never auto-softened. A project
    // may relax specific rules in policy.json deliberately, but the shipped
    // default enforces them because conventional commits drive the git-cliff
    // version/changelog automation.
    let policy: serde_json::Value =
        serde_json::from_str(&read(&root, ".codeflow/policy.json")).unwrap();
    // The fixture policy ships commit_format + secret_scan as block; the old
    // softening would have flipped commit_format to warn. Both stay block, so
    // minimal now enforces git discipline exactly like the other tiers.
    assert_eq!(
        policy["git"]["commit_format"], "block",
        "enforced, not softened to warn"
    );
    assert_eq!(policy["git"]["secret_scan"], "block", "never softened");
    assert!(read(&root, ".codeflow/project.toml").contains("tier = \"minimal\""));
}

#[test]
fn tier_upgrade_is_additive() {
    isolate_git();
    let (_a, assets) = fixture_assets(false);
    let (_p, root) = project_dir();

    scaffold::init(&assets, &root, &opts(Some(Tier::Minimal), "2.0.0")).unwrap();
    // User customizes AGENTS.md outside the markers.
    let agents = read(&root, "AGENTS.md");
    std::fs::write(root.join("AGENTS.md"), format!("{agents}\nMy own rules.\n")).unwrap();

    let report = scaffold::init(&assets, &root, &opts(Some(Tier::Standard), "2.0.0")).unwrap();
    assert_eq!(action_of(&report, "AGENTS.md"), Action::Unchanged);
    assert_eq!(
        action_of(&report, ".claude/workflows/develop.md"),
        Action::Created
    );
    assert_eq!(
        action_of(&report, ".codeflow/git-hooks/pre-commit"),
        Action::Unchanged
    );
    assert!(read(&root, "AGENTS.md").contains("My own rules."));
    assert!(read(&root, ".codeflow/project.toml").contains("tier = \"standard\""));

    let report = scaffold::init(&assets, &root, &opts(Some(Tier::Full), "2.0.0")).unwrap();
    assert_eq!(
        action_of(&report, "project-management/templates/epic.md"),
        Action::Created
    );
    assert!(read(&root, "project-management/templates/epic.md").contains("{{EPIC_ID}}"));

    // Downgrade request is refused (stop managing, never delete).
    let report = scaffold::init(&assets, &root, &opts(Some(Tier::Minimal), "2.0.0")).unwrap();
    assert!(read(&root, ".codeflow/project.toml").contains("tier = \"full\""));
    assert!(report.notes.iter().any(|n| n.contains("downgrade")));
}

#[test]
fn full_tier_init_after_standard_reports_pm_templates_created() {
    isolate_git();
    let (_a, assets) = fixture_assets(false);
    let (_p, root) = project_dir();

    scaffold::init(&assets, &root, &opts(Some(Tier::Standard), "2.0.0")).unwrap();
    assert!(
        !root.join("project-management").exists(),
        "pm templates are full-tier only"
    );

    let report = scaffold::init(&assets, &root, &opts(Some(Tier::Full), "2.0.0")).unwrap();
    let epic = report
        .files
        .iter()
        .find(|f| f.dest == "project-management/templates/epic.md")
        .expect("pm template reported");
    assert_eq!(
        epic.action,
        Action::Created,
        "did not pre-exist: must be created"
    );
    assert!(
        !epic.notes.iter().any(|n| n.contains("adopted")),
        "a freshly installed file must never be reported as adopted"
    );
}

#[test]
fn rerun_after_interrupted_init_reports_created_not_adopted() {
    isolate_git();
    let (_a, assets) = fixture_assets(false);
    let (_p, root) = project_dir();

    scaffold::init(&assets, &root, &opts(None, "2.0.0")).unwrap();

    // Simulate an init that wrote the file (and its baseline) but died before
    // storing the installed record: drop the record, keep file + baseline.
    let manifest_path = root.join(".codeflow/manifest.json");
    let mut manifest: serde_json::Value =
        serde_json::from_str(&read(&root, ".codeflow/manifest.json")).unwrap();
    manifest["files"]
        .as_object_mut()
        .unwrap()
        .remove(".claude/workflows/develop.md")
        .expect("record existed");
    std::fs::write(
        &manifest_path,
        serde_json::to_string_pretty(&manifest).unwrap(),
    )
    .unwrap();

    let report = scaffold::init(&assets, &root, &opts(None, "2.0.0")).unwrap();
    let file = report
        .files
        .iter()
        .find(|f| f.dest == ".claude/workflows/develop.md")
        .unwrap();
    assert_eq!(
        file.action,
        Action::Created,
        "codeflow wrote it (baseline matches): the rerun completes the create"
    );
    assert!(
        !file.notes.iter().any(|n| n.contains("adopted")),
        "must not claim adoption of a file the user never created"
    );
    // The record is restored: a third run is a plain unchanged.
    let report = scaffold::init(&assets, &root, &opts(None, "2.0.0")).unwrap();
    assert_eq!(
        action_of(&report, ".claude/workflows/develop.md"),
        Action::Unchanged
    );
}

#[test]
fn init_adopts_genuinely_preexisting_identical_file_as_unchanged() {
    isolate_git();
    let (_a, assets) = fixture_assets(false);
    let (_p, root) = project_dir();

    // The user already has a file identical to the shipped asset, and
    // codeflow never touched this project (no baseline): genuine adoption.
    std::fs::create_dir_all(root.join(".claude/workflows")).unwrap();
    std::fs::write(root.join(".claude/workflows/develop.md"), DEVELOP_V1).unwrap();

    let report = scaffold::init(&assets, &root, &opts(None, "2.0.0")).unwrap();
    let file = report
        .files
        .iter()
        .find(|f| f.dest == ".claude/workflows/develop.md")
        .unwrap();
    assert_eq!(
        file.action,
        Action::Unchanged,
        "pre-existing file: unchanged"
    );
    assert!(
        file.notes.iter().any(|n| n.contains("adopted as managed")),
        "adoption is reported, never silent"
    );
    // Init did not write it, so no later update may delete it.
    let installed =
        codeflow_core::scaffold::state::InstalledManifest::load_or_default(&root, "2.0.0").unwrap();
    assert!(installed.is_preexisting(".claude/workflows/develop.md"));
    assert!(installed
        .files
        .keys()
        .any(|dest| dest != ".claude/workflows/develop.md" && !installed.is_preexisting(dest)));
}

#[test]
fn init_into_existing_repo_is_nondestructive() {
    isolate_git();
    let (_a, assets) = fixture_assets(false);
    let (_p, root) = project_dir();

    // A lived-in repo: commits, AGENTS.md, settings.json, husky, gitignore.
    git(&root, &["init", "--quiet"]);
    std::fs::write(
        root.join("AGENTS.md"),
        "# My agents\n\ncustom instructions\n",
    )
    .unwrap();
    std::fs::write(root.join(".gitignore"), "node_modules/\n").unwrap();
    std::fs::create_dir_all(root.join(".claude")).unwrap();
    std::fs::write(
        root.join(".claude/settings.json"),
        r#"{
  "model": "opus",
  "permissions": { "defaultMode": "plan", "deny": ["Read(secrets/**)"] },
  "hooks": {
    "PreToolUse": [ {"matcher": "Bash", "hooks": [{"type": "command", "command": "./my-guard.sh"}]} ]
  }
}"#,
    )
    .unwrap();
    std::fs::create_dir_all(root.join(".husky")).unwrap();
    std::fs::write(root.join(".husky/pre-commit"), "npx lint-staged\n").unwrap();
    git(&root, &["add", "-A"]);
    git(
        &root,
        &[
            "-c",
            "user.name=u",
            "-c",
            "user.email=u@x",
            "commit",
            "-qm",
            "chore: seed",
        ],
    );

    let report = scaffold::init(&assets, &root, &opts(None, "2.0.0")).unwrap();

    // AGENTS.md: block appended, user content untouched.
    assert_eq!(action_of(&report, "AGENTS.md"), Action::Merged);
    let agents = read(&root, "AGENTS.md");
    assert!(agents.starts_with("# My agents"));
    assert!(agents.contains("custom instructions"));
    assert!(agents.contains("codeflow:managed:begin"));
    assert!(agents.contains("rules v1 for proj"));

    // .gitignore: hash-marker block appended.
    let gitignore = read(&root, ".gitignore");
    assert!(gitignore.starts_with("node_modules/"));
    assert!(gitignore.contains("# codeflow:managed:begin"));
    assert!(gitignore.contains(".env"));

    // settings.json: structured merge with a printed report.
    assert_eq!(action_of(&report, ".claude/settings.json"), Action::Merged);
    let settings: serde_json::Value =
        serde_json::from_str(&read(&root, ".claude/settings.json")).unwrap();
    assert_eq!(settings["model"], "opus");
    assert_eq!(
        settings["permissions"]["defaultMode"], "plan",
        "user value preserved"
    );
    let deny = settings["permissions"]["deny"].as_array().unwrap();
    assert!(deny.iter().any(|d| d == "Read(secrets/**)"));
    assert!(deny.iter().any(|d| d == "Read(**/.env)"));
    let hooks = settings["hooks"]["PreToolUse"][0]["hooks"]
        .as_array()
        .unwrap();
    assert!(hooks.iter().any(|h| h["command"] == "./my-guard.sh"));
    assert!(hooks
        .iter()
        .any(|h| h["command"] == "codeflow hook git-guard"));
    let merge_notes = &report
        .files
        .iter()
        .find(|f| f.dest == ".claude/settings.json")
        .unwrap()
        .notes;
    assert!(
        merge_notes.iter().any(|n| n.contains("git-guard")),
        "merge report printed"
    );

    // husky: hooks left alone, recorded unwired, instructions printed.
    assert_eq!(git_config(&root, "core.hooksPath"), "");
    assert!(read(&root, ".codeflow/project.toml").contains("git_hooks = \"unwired\""));
    assert!(report.notes.iter().any(|n| n.contains("husky")));
    assert_eq!(read(&root, ".husky/pre-commit"), "npx lint-staged\n");

    // Existing history: no scaffold commit on top of the user's branch.
    assert_eq!(git(&root, &["rev-list", "--count", "HEAD"]), "1");
}

#[test]
fn init_is_idempotent() {
    isolate_git();
    let (_a, assets) = fixture_assets(false);
    let (_p, root) = project_dir();

    scaffold::init(&assets, &root, &opts(None, "2.0.0")).unwrap();
    let agents_before = read(&root, "AGENTS.md");
    let report = scaffold::init(&assets, &root, &opts(None, "2.0.0")).unwrap();

    assert_eq!(
        report.count(Action::Created),
        0,
        "second run creates nothing"
    );
    assert_eq!(report.count(Action::Changed), 0);
    assert_eq!(read(&root, "AGENTS.md"), agents_before);
    assert!(report.count(Action::Unchanged) > 0);
}

/// A clone of a new project holds the changelog and the fragment folder:
/// both are in the scaffold commit, at every tier.
#[test]
fn a_new_project_starts_with_a_changelog_and_a_fragment_folder() {
    for tier in [Tier::Minimal, Tier::Standard, Tier::Full] {
        isolate_git();
        let (_a, assets) = fixture_assets(false);
        let (_p, root) = project_dir();

        let report = scaffold::init(&assets, &root, &opts(Some(tier), "2.0.0")).unwrap();

        for dest in ["CHANGELOG.md", "changelog.d/.gitkeep"] {
            assert_eq!(action_of(&report, dest), Action::Created);
        }
        let committed = git(&root, &["show", "HEAD:CHANGELOG.md"]);
        assert!(committed.starts_with("# Changelog\n"), "{committed}");
        assert!(committed.contains("the users of proj,"), "{committed}");
        assert!(committed.ends_with("## [Unreleased]"), "{committed}");
        assert_eq!(
            git(
                &root,
                &["ls-tree", "-r", "--name-only", "HEAD", "changelog.d"]
            ),
            "changelog.d/.gitkeep"
        );
        assert_eq!(git(&root, &["status", "--porcelain"]), "");
        // The project owns both, so nothing records them as managed.
        assert!(!read(&root, ".codeflow/manifest.json").contains("hangelog"));
    }
}

/// Takes a project back to what an `init` without a changelog left. It asks
/// for neither path, so it does the same to a project that never had them.
fn without_changelog(root: &Path) {
    if root.join("CHANGELOG.md").exists() {
        std::fs::remove_file(root.join("CHANGELOG.md")).unwrap();
    }
    if root.join("changelog.d").exists() {
        std::fs::remove_dir_all(root.join("changelog.d")).unwrap();
    }
}

/// Anything but an ordinary empty file under the name `.gitkeep` belongs to
/// the project: nothing of it is committed, and no changelog comes beside it.
#[test]
fn a_gitkeep_that_is_not_an_empty_file_is_never_staged() {
    fn folder(keep: &Path, _: &Path) {
        std::fs::create_dir(keep).unwrap();
        std::fs::write(keep.join("private.txt"), "not for the commit\n").unwrap();
    }
    fn written_in(keep: &Path, _: &Path) {
        std::fs::write(keep, "not for the commit\n").unwrap();
    }
    #[cfg(unix)]
    fn link_to_a_file(keep: &Path, outside: &Path) {
        std::fs::write(outside.join("empty"), "").unwrap();
        std::os::unix::fs::symlink(outside.join("empty"), keep).unwrap();
    }
    #[cfg(unix)]
    fn link_to_nothing(keep: &Path, outside: &Path) {
        std::os::unix::fs::symlink(outside.join("missing"), keep).unwrap();
    }
    type Make = fn(&Path, &Path);
    let cases: &[(&str, Make)] = &[
        ("a folder", folder),
        ("a file with text", written_in),
        #[cfg(unix)]
        ("a link to an empty file", link_to_a_file),
        #[cfg(unix)]
        ("a link to nothing", link_to_nothing),
    ];
    for (case, make) in cases {
        isolate_git();
        let (_a, assets) = fixture_assets(false);
        let (_p, root) = project_dir();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.join("changelog.d")).unwrap();
        make(&root.join("changelog.d/.gitkeep"), outside.path());

        let report = scaffold::init(&assets, &root, &opts(None, "2.0.0")).unwrap();

        assert_eq!(action_of(&report, "changelog.d"), Action::Skipped, "{case}");
        let committed = git(&root, &["ls-tree", "-r", "--name-only", "HEAD"]);
        assert!(!committed.contains("changelog"), "{case}: {committed}");
        assert!(!root.join("CHANGELOG.md").exists(), "{case}");
        assert!(!outside.path().join("missing").exists(), "{case}");
    }
}

/// A run that stops after its records are written and before its commit is
/// finished by the next one, with both files in the scaffold commit.
#[test]
fn an_init_stopped_before_its_commit_is_finished_by_the_next() {
    isolate_git();
    let (_a, assets) = fixture_assets(false);
    let (_p, root) = project_dir();
    git(&root, &["init", "-q"]);
    // Git takes this file for a running command and refuses to stage.
    std::fs::write(root.join(".git/index.lock"), "").unwrap();
    scaffold::init(&assets, &root, &opts(None, "2.0.0")).unwrap_err();
    assert!(root.join(".codeflow/manifest.json").exists());
    std::fs::remove_file(root.join(".git/index.lock")).unwrap();

    scaffold::init(&assets, &root, &opts(None, "2.0.0")).unwrap();

    let committed = git(&root, &["ls-tree", "-r", "--name-only", "HEAD"]);
    for dest in ["CHANGELOG.md", "changelog.d/.gitkeep"] {
        assert!(committed.lines().any(|line| line == dest), "{committed}");
    }
}

/// A project set up before `init` made a changelog never gets one: not from
/// `update`, and not from a second `init`, a tier upgrade or `--force`.
#[test]
fn an_existing_project_never_gets_a_changelog() {
    isolate_git();
    let (_a, assets) = fixture_assets(false);
    let (_b, newer) = fixture_assets(true);
    let (_p, root) = project_dir();
    scaffold::init(&assets, &root, &opts(Some(Tier::Standard), "2.0.0")).unwrap();
    without_changelog(&root);

    let assert_none = |step: &str| {
        assert!(!root.join("CHANGELOG.md").exists(), "{step}");
        assert!(!root.join("changelog.d").exists(), "{step}");
    };
    // The installed manifest alone still says that this is an old project.
    std::fs::remove_file(root.join(".codeflow/project.toml")).unwrap();
    scaffold::init(&assets, &root, &opts(Some(Tier::Standard), "2.0.0")).unwrap();
    assert_none("init without project.toml");
    checked_update(&newer, &root, &update_opts("2.1.0")).unwrap();
    assert_none("update");
    let mut forced_update = update_opts("2.1.0");
    forced_update.force = true;
    checked_update(&newer, &root, &forced_update).unwrap();
    assert_none("update --force");
    scaffold::init(&newer, &root, &opts(None, "2.1.0")).unwrap();
    assert_none("init");
    let mut upgrade = opts(Some(Tier::Full), "2.1.0");
    upgrade.force = true;
    scaffold::init(&newer, &root, &upgrade).unwrap();
    assert_none("init --full --force");
}

/// What people wrote since the first run stays, in the changelog and in the
/// folder, through a second `init`, `--force` and `update`.
#[test]
fn a_second_init_and_an_update_leave_written_notes_alone() {
    isolate_git();
    let (_a, assets) = fixture_assets(false);
    let (_b, newer) = fixture_assets(true);
    let (_p, root) = project_dir();
    scaffold::init(&assets, &root, &opts(None, "2.0.0")).unwrap();
    let mut notes = read(&root, "CHANGELOG.md");
    notes.push_str("\n### Added\n\n- A first note.\n");
    std::fs::write(root.join("CHANGELOG.md"), &notes).unwrap();
    std::fs::write(root.join("changelog.d/one.md"), "### Fixed\n").unwrap();
    std::fs::remove_file(root.join("changelog.d/.gitkeep")).unwrap();

    let mut forced = opts(None, "2.0.0");
    scaffold::init(&assets, &root, &forced).unwrap();
    forced.force = true;
    scaffold::init(&assets, &root, &forced).unwrap();
    checked_update(&newer, &root, &update_opts("2.1.0")).unwrap();

    assert_eq!(read(&root, "CHANGELOG.md"), notes);
    assert_eq!(read(&root, "changelog.d/one.md"), "### Fixed\n");
    assert!(!root.join("changelog.d/.gitkeep").exists());
}

/// A file that is there before the first `init` stays byte for byte, also
/// with `--force`, is not committed, and gets no fragment folder beside it.
#[test]
fn a_changelog_that_is_there_before_init_is_never_touched() {
    for force in [false, true] {
        isolate_git();
        let (_a, assets) = fixture_assets(false);
        let (_p, root) = project_dir();
        std::fs::write(root.join("CHANGELOG.md"), "# My notes\r\n").unwrap();

        let mut options = opts(None, "2.0.0");
        options.force = force;
        let report = scaffold::init(&assets, &root, &options).unwrap();

        assert_eq!(action_of(&report, "CHANGELOG.md"), Action::Skipped);
        assert_eq!(read(&root, "CHANGELOG.md"), "# My notes\r\n");
        assert!(!root.join("changelog.d").exists());
        assert_eq!(
            git(&root, &["status", "--porcelain"]),
            "?? CHANGELOG.md",
            "the project's own file is left for the project to commit"
        );
    }
}

#[test]
fn init_notes_codex_posture_when_codex_layer_present() {
    isolate_git();
    let (_a, assets) = fixture_assets(false);
    let (_p, root) = project_dir();
    // The codex layer on disk, as the real standard/full manifest installs it.
    std::fs::create_dir_all(root.join(".codex")).unwrap();
    std::fs::write(root.join(".codex/hooks.json"), "{}").unwrap();
    std::fs::write(
        root.join(".codex/config.toml"),
        "approval_policy = \"on-request\"\n",
    )
    .unwrap();

    let report = scaffold::init(&assets, &root, &opts(None, "2.0.0")).unwrap();

    // One note: the permission preset configured Claude Code only; codex
    // posture lives in .codex/config.toml, and its in-session guards need the
    // one-time /hooks trust inside codex.
    let note = report
        .notes
        .iter()
        .find(|n| n.contains(".codex/config.toml"))
        .expect("codex posture note in the init report");
    assert!(
        note.contains("permission preset"),
        "scopes the Claude Code preset: {note}"
    );
    assert!(
        note.contains("`/hooks`"),
        "points at the one-time trust step: {note}"
    );
}

#[test]
fn init_without_codex_layer_has_no_codex_note() {
    isolate_git();
    let (_a, assets) = fixture_assets(false);
    let (_p, root) = project_dir();
    let report = scaffold::init(&assets, &root, &opts(None, "2.0.0")).unwrap();
    assert!(
        !report.notes.iter().any(|n| n.contains("codex")),
        "no codex note when no .codex/ layer exists: {:?}",
        report.notes
    );
}

#[test]
fn init_force_overwrites_unmanaged_file() {
    isolate_git();
    let (_a, assets) = fixture_assets(false);
    let (_p, root) = project_dir();

    std::fs::create_dir_all(root.join(".claude/workflows")).unwrap();
    std::fs::write(root.join(".claude/workflows/develop.md"), "mine\n").unwrap();

    let report = scaffold::init(&assets, &root, &opts(None, "2.0.0")).unwrap();
    assert_eq!(
        action_of(&report, ".claude/workflows/develop.md"),
        Action::Skipped
    );
    assert_eq!(read(&root, ".claude/workflows/develop.md"), "mine\n");

    let mut forced = opts(None, "2.0.0");
    forced.force = true;
    let report = scaffold::init(&assets, &root, &forced).unwrap();
    assert_eq!(
        action_of(&report, ".claude/workflows/develop.md"),
        Action::Forced
    );
    assert_eq!(read(&root, ".claude/workflows/develop.md"), DEVELOP_V1);
}

#[test]
fn init_records_answers_and_detects_stack() {
    isolate_git();
    let (_a, assets) = fixture_assets(false);
    let (_p, root) = project_dir();
    std::fs::write(root.join("Cargo.toml"), "[package]\n").unwrap();

    let options = InitOptions {
        tier: None,
        force: false,
        binary_version: "2.0.0".to_string(),
        answers: InitAnswers {
            product_one_liner: Some("a discipline layer".to_string()),
            areas: Some(vec!["core".to_string(), "cli".to_string()]),
            permission_preset: Some("acceptEdits".to_string()),
        },
    };
    scaffold::init(&assets, &root, &options).unwrap();

    let product = read(&root, "docs/product.md");
    assert!(product.contains("a discipline layer"));
    assert!(product.contains("stack: rust"));
    assert!(product.contains("areas: core, cli"));
    let settings: serde_json::Value =
        serde_json::from_str(&read(&root, ".claude/settings.json")).unwrap();
    assert_eq!(settings["permissions"]["defaultMode"], "acceptEdits");
    let toml = read(&root, ".codeflow/project.toml");
    assert!(toml.contains("permission_preset = \"acceptEdits\""));
    assert!(toml.contains("stack = \"rust\""));
}

#[test]
fn standard_init_points_to_consuming_project_customization() {
    isolate_git();
    let (_a, assets) = fixture_assets(false);
    let (_p, root) = project_dir();
    let report = scaffold::init(&assets, &root, &opts(Some(Tier::Standard), "2.0.0")).unwrap();
    let note = report
        .notes
        .iter()
        .find(|note| note.contains("/cf-customize"))
        .expect("standard init prints the customization next step");
    for artifact in [
        "docs/product.md",
        "docs/architecture.md",
        "AGENTS.md",
        "CLAUDE.md",
    ] {
        assert!(
            note.contains(artifact),
            "customization note misses {artifact}"
        );
    }
    assert!(note.contains("tools/MCPs"));
    assert!(note.contains("effective settings"));
}

#[test]
fn minimal_init_does_not_advertise_an_uninstalled_skill() {
    isolate_git();
    let (_a, assets) = fixture_assets(false);
    let (_p, root) = project_dir();
    let report = scaffold::init(&assets, &root, &opts(Some(Tier::Minimal), "2.0.0")).unwrap();
    assert!(
        !report
            .notes
            .iter()
            .any(|note| note.contains("/cf-customize")),
        "minimal tier must not point to a skill it does not install"
    );
}

// --- update -----------------------------------------------------------------

fn init_v1(root: &Path) -> tempfile::TempDir {
    let (assets_dir, assets) = fixture_assets(false);
    scaffold::init(&assets, root, &opts(None, "2.0.0")).unwrap();
    assets_dir
}

/// Include untracked files, baselines and the digest table, not just git's diff.
fn tree_bytes(root: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    fn visit(root: &Path, dir: &Path, files: &mut std::collections::BTreeMap<PathBuf, Vec<u8>>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                visit(root, &path, files);
            } else {
                files.insert(
                    path.strip_prefix(root).unwrap().into(),
                    std::fs::read(path).unwrap(),
                );
            }
        }
    }
    let mut files = std::collections::BTreeMap::new();
    visit(root, root, &mut files);
    files
}

#[test]
fn init_tier_upgrade_refuses_an_older_binary_without_writing_any_file() {
    isolate_git();
    for (force, has_repo) in [(false, true), (true, true), (false, false)] {
        let (_p, root) = project_dir();
        let (_a1, assets_v1) = fixture_assets(false);
        scaffold::init(&assets_v1, &root, &opts(Some(Tier::Minimal), "2.0.0")).unwrap();
        let state_path = root.join(".codeflow/project.toml");
        let state = read(&root, ".codeflow/project.toml");
        std::fs::write(&state_path, format!("{state}\n[scaffold_sha256]\nversion = \"2.0.0\"\nx86_64-unknown-linux-gnu = \"{}\"\n", "a".repeat(64))).unwrap();
        let (_a2, assets_v2) = fixture_assets(true);
        let mut options = opts(Some(Tier::Standard), "1.9.0");
        options.force = force;
        if !has_repo {
            std::fs::remove_dir_all(root.join(".git")).unwrap();
        }
        let before = tree_bytes(&root);
        let result = scaffold::init(&assets_v2, &root, &options);
        assert_eq!(
            tree_bytes(&root),
            before,
            "init refusal must leave every byte intact"
        );
        let message = result.unwrap_err().to_string();
        assert!(message.contains("1.9.0"), "{message}");
        assert!(message.contains("2.0.0"), "{message}");
        assert!(message.contains("install the pinned version"), "{message}");
    }
}

#[test]
fn init_tier_upgrade_refuses_an_unparsable_pin_without_writing_any_file() {
    isolate_git();
    let (_p, root) = project_dir();
    let (_a, assets) = fixture_assets(false);
    scaffold::init(&assets, &root, &opts(Some(Tier::Minimal), "2.0.0")).unwrap();
    let path = root.join(".codeflow/project.toml");
    let state = read(&root, ".codeflow/project.toml").replace(
        "scaffold_version = \"2.0.0\"",
        "scaffold_version = \"broken\"",
    );
    std::fs::write(path, state).unwrap();
    let before = tree_bytes(&root);
    let result = scaffold::init(&assets, &root, &opts(Some(Tier::Standard), "2.1.0"));
    assert_eq!(tree_bytes(&root), before);
    let message = result.unwrap_err().to_string();
    // TSK-1029: the refusal names the file, never the value it holds.
    assert!(!message.contains("broken"), "{message}");
    assert!(message.contains(".codeflow/project.toml"), "{message}");
    assert!(message.contains("correct it and retry"), "{message}");
    assert!(!message.contains("older"), "{message}");
}

#[test]
fn update_refuses_an_older_binary_without_writing_any_file() {
    isolate_git();
    for force in [false, true] {
        let (_p, root) = project_dir();
        let _v1 = init_v1(&root);
        let state_path = root.join(".codeflow/project.toml");
        let state = read(&root, ".codeflow/project.toml");
        std::fs::write(&state_path, format!("{state}\n[scaffold_sha256]\nversion = \"2.0.0\"\nx86_64-unknown-linux-gnu = \"{}\"\n", "a".repeat(64))).unwrap();
        let (_a2, assets_v2) = fixture_assets(true);
        let mut options = update_opts("1.9.0");
        options.force = force;
        options.diff_out = Some(root.join("update.diff"));
        let before = tree_bytes(&root);
        let result = checked_update(&assets_v2, &root, &options);
        assert_eq!(
            tree_bytes(&root),
            before,
            "refusal must leave every byte intact"
        );
        let message = result.unwrap_err().to_string();
        assert!(message.contains("1.9.0"), "{message}");
        assert!(message.contains("2.0.0"), "{message}");
        assert!(message.contains("install the pinned version"), "{message}");
    }
}

#[test]
fn update_refuses_an_unparsable_pin_without_writing_any_file() {
    isolate_git();
    for pin in [
        "broken",
        "",
        "2.no.0",
        "2..0",
        "2.0.0-",
        "2.0.0+",
        "2.0.0-01",
        "18446744073709551616.0.0",
    ] {
        let (_p, root) = project_dir();
        let _v1 = init_v1(&root);
        let path = root.join(".codeflow/project.toml");
        let state = read(&root, ".codeflow/project.toml").replace(
            "scaffold_version = \"2.0.0\"",
            &format!("scaffold_version = \"{pin}\""),
        );
        std::fs::write(path, state).unwrap();
        let (_a2, assets_v2) = fixture_assets(true);
        let before = tree_bytes(&root);
        let result = checked_update(&assets_v2, &root, &update_opts("2.1.0"));
        assert_eq!(tree_bytes(&root), before, "invalid pin {pin:?}");
        let message = result.unwrap_err().to_string();
        // TSK-1029: the refusal names the file, never the value it holds.
        assert!(pin.is_empty() || !message.contains(pin), "{message}");
        assert!(message.contains("scaffold_version"), "{message}");
        assert!(message.contains(".codeflow/project.toml"), "{message}");
        assert!(message.contains("correct it and retry"), "{message}");
        assert!(!message.contains("older"), "{message}");
    }
}

#[test]
fn update_with_an_equal_binary_still_refreshes_managed_files() {
    isolate_git();
    let (_p, root) = project_dir();
    let _v1 = init_v1(&root);
    let (_a2, assets_v2) = fixture_assets(true);
    checked_update(&assets_v2, &root, &update_opts("2.0.0")).unwrap();
    assert_eq!(read(&root, ".claude/workflows/develop.md"), DEVELOP_V2);
    assert!(read(&root, ".codeflow/project.toml").contains("scaffold_version = \"2.0.0\""));
}

#[test]
fn update_compares_prereleases_and_ignores_build_metadata() {
    isolate_git();
    for (pin, binary, allowed) in [
        ("2.0.0", "2.0.0-rc.1", false),
        ("2.0.0-rc.10", "2.0.0-rc.2", false),
        ("2.0.0-rc.2", "2.0.0-rc.10", true),
        ("2.0.0-rc.1", "2.0.0", true),
        ("2.0.0+build.1", "2.0.0+build.2", true),
        ("2.0.1+build.1", "2.0.0+build.2", false),
    ] {
        let (_p, root) = project_dir();
        let (_a1, assets_v1) = fixture_assets(false);
        scaffold::init(&assets_v1, &root, &opts(None, pin)).unwrap();
        let (_a2, assets_v2) = fixture_assets(true);
        let before = tree_bytes(&root);
        let result = checked_update(&assets_v2, &root, &update_opts(binary));
        assert_eq!(result.is_ok(), allowed, "{pin} -> {binary}: {result:?}");
        if !allowed {
            assert_eq!(tree_bytes(&root), before);
        }
    }
}

#[test]
fn update_replaces_unmodified_managed_files() {
    isolate_git();
    let (_p, root) = project_dir();
    let _v1 = init_v1(&root);

    let (_a2, assets_v2) = fixture_assets(true);
    let report = checked_update(&assets_v2, &root, &update_opts("2.1.0")).unwrap();

    assert_eq!(
        action_of(&report, ".claude/workflows/develop.md"),
        Action::Changed
    );
    assert_eq!(
        report.count(Action::Removed),
        0,
        "nothing is pruned when the manifest still ships every file"
    );
    assert_eq!(read(&root, ".claude/workflows/develop.md"), DEVELOP_V2);
    assert_eq!(
        read(&root, ".codeflow/.baseline/.claude/workflows/develop.md"),
        DEVELOP_V2,
        "baseline refreshed"
    );
    assert!(read(&root, ".codeflow/project.toml").contains("scaffold_version = \"2.1.0\""));
    assert!(read(&root, ".codeflow/manifest.json").contains("\"scaffold_version\": \"2.1.0\""));
}

#[test]
fn update_keeps_existing_user_owned_baseline_stable_after_root_rename() {
    isolate_git();
    let (project, root) = project_dir();
    let _v1 = init_v1(&root);

    let live_before = read(&root, "docs/product.md");
    let baseline_before = read(&root, ".codeflow/.baseline/docs/product.md");
    let manifest_before: serde_json::Value =
        serde_json::from_str(&read(&root, ".codeflow/manifest.json")).unwrap();
    let hash_before = manifest_before["files"]["docs/product.md"]["sha256"]
        .as_str()
        .unwrap()
        .to_string();

    let renamed_root = project.path().join("linked-worktree-name");
    std::fs::rename(&root, &renamed_root).unwrap();
    let (_a2, assets_v2) = fixture_assets(true);
    let report = checked_update(&assets_v2, &renamed_root, &update_opts("2.1.0")).unwrap();

    assert_eq!(action_of(&report, "docs/product.md"), Action::Skipped);
    assert_eq!(read(&renamed_root, "docs/product.md"), live_before);
    assert_eq!(
        read(&renamed_root, ".codeflow/.baseline/docs/product.md"),
        baseline_before,
        "a linked worktree name must not rewrite a write-once doc baseline"
    );
    let manifest_after: serde_json::Value =
        serde_json::from_str(&read(&renamed_root, ".codeflow/manifest.json")).unwrap();
    assert_eq!(
        manifest_after["files"]["docs/product.md"]["sha256"].as_str(),
        Some(hash_before.as_str()),
        "a linked worktree name must not rewrite the installed snapshot hash"
    );
}

#[test]
fn update_restores_a_missing_user_owned_baseline_without_touching_the_live_file() {
    isolate_git();
    let (_project, root) = project_dir();
    let _v1 = init_v1(&root);

    let live_before = read(&root, "docs/product.md");
    let baseline_before = read(&root, ".codeflow/.baseline/docs/product.md");
    std::fs::remove_file(root.join(".codeflow/.baseline/docs/product.md")).unwrap();

    let (_a2, assets_v2) = fixture_assets(true);
    let report = checked_update(&assets_v2, &root, &update_opts("2.1.0")).unwrap();

    assert_eq!(action_of(&report, "docs/product.md"), Action::Skipped);
    assert_eq!(read(&root, "docs/product.md"), live_before);
    assert_eq!(
        read(&root, ".codeflow/.baseline/docs/product.md"),
        baseline_before,
        "a missing write-once baseline should self-heal from the current scaffold"
    );
    let notes = &report
        .files
        .iter()
        .find(|file| file.dest == "docs/product.md")
        .unwrap()
        .notes;
    assert!(notes.iter().any(|note| note.contains("baseline restored")));
}

#[test]
fn update_three_way_merges_user_modified_file() {
    isolate_git();
    let (_p, root) = project_dir();
    let _v1 = init_v1(&root);

    // User edits the tail; upstream v2 edits the head. Disjoint = clean merge.
    let mine =
        read(&root, ".claude/workflows/develop.md").replace("step eight", "step eight (mine)");
    std::fs::write(root.join(".claude/workflows/develop.md"), &mine).unwrap();

    let (_a2, assets_v2) = fixture_assets(true);
    let report = checked_update(&assets_v2, &root, &update_opts("2.1.0")).unwrap();

    assert_eq!(
        action_of(&report, ".claude/workflows/develop.md"),
        Action::Merged
    );
    let merged = read(&root, ".claude/workflows/develop.md");
    assert!(
        merged.contains("step one (improved)"),
        "upstream change applied"
    );
    assert!(merged.contains("step eight (mine)"), "user change kept");
    assert!(!root.join(".claude/workflows/develop.md.new").exists());
}

#[test]
fn update_twice_preserves_merged_user_edits() {
    // Regression: after a clean 3-way merge, a SECOND `codeflow update` must not
    // silently wipe the merged-in user edits. The bug recorded hash(merged) as
    // the manifest hash, so the next run classified the file "unmodified" and
    // overwrote it with the pristine shipped version.
    isolate_git();
    let (_p, root) = project_dir();
    let _v1 = init_v1(&root);

    let mine =
        read(&root, ".claude/workflows/develop.md").replace("step eight", "step eight (mine)");
    std::fs::write(root.join(".claude/workflows/develop.md"), &mine).unwrap();

    let (_a2, assets_v2) = fixture_assets(true);
    // First update: clean 3-way merge (upstream head change + user tail edit).
    let r1 = checked_update(&assets_v2, &root, &update_opts("2.1.0")).unwrap();
    assert_eq!(
        action_of(&r1, ".claude/workflows/develop.md"),
        Action::Merged
    );
    let after1 = read(&root, ".claude/workflows/develop.md");
    assert!(after1.contains("step eight (mine)") && after1.contains("step one (improved)"));

    // Second update against the SAME assets (no new upstream change): the merged
    // user edit must survive.
    let _r2 = checked_update(&assets_v2, &root, &update_opts("2.1.0")).unwrap();
    let after2 = read(&root, ".claude/workflows/develop.md");
    assert!(
        after2.contains("step eight (mine)"),
        "second update wiped the merged user edit"
    );
    assert!(!root.join(".claude/workflows/develop.md.new").exists());
}

#[test]
fn update_resolved_conflict_stays_resolved() {
    isolate_git();
    let (_p, root) = project_dir();
    let _v1 = init_v1(&root);
    let dest = ".claude/workflows/develop.md";
    let mine = DEVELOP_V1.replace("step one", "step one (project)");
    std::fs::write(root.join(dest), &mine).unwrap();
    let (_a2, assets_v2) = fixture_assets(true);
    let first = checked_update(&assets_v2, &root, &update_opts("2.1.0")).unwrap();
    assert_eq!(action_of(&first, dest), Action::Conflicted);
    assert_shipped_baseline(&root, dest, DEVELOP_V1);

    let resolved = DEVELOP_V2.replace("step one (improved)", "step one (project)");
    std::fs::write(root.join(format!("{dest}.new")), &resolved).unwrap();
    std::fs::rename(root.join(format!("{dest}.new")), root.join(dest)).unwrap();
    let second = checked_update(&assets_v2, &root, &update_opts("2.1.0")).unwrap();
    assert_eq!(action_of(&second, dest), Action::KeptUserModified);
    assert!(!second.has_conflicts());
    assert_eq!(read(&root, dest), resolved);
    assert!(!root.join(format!("{dest}.new")).exists());
    assert_shipped_baseline(&root, dest, DEVELOP_V2);
}

// Doctor previews through `decide`: an open proposal stays a conflict there,
// while the update itself refuses until the proposal is resolved.
#[test]
fn update_preview_reports_an_open_proposal_as_a_conflict() {
    isolate_git();
    let (_p, root) = project_dir();
    let _v1 = init_v1(&root);
    let dest = ".claude/workflows/develop.md";
    std::fs::write(
        root.join(dest),
        DEVELOP_V1.replace("step one", "step one (project)"),
    )
    .unwrap();
    let (_a2, source) = fixture_assets(true);
    let first = checked_update(&source, &root, &update_opts("2.1.0")).unwrap();
    assert_eq!(action_of(&first, dest), Action::Conflicted);
    assert!(root
        .join(format!(".codeflow/.pending-update/{dest}.json"))
        .exists());

    let decision = scaffold::update::decide(&source, &root, dest, "2.1.0").unwrap();
    assert!(
        matches!(
            decision,
            Some(scaffold::update::Decision::ConflictProposal(_))
        ),
        "{decision:?}"
    );
    let error = checked_update(&source, &root, &update_opts("2.1.0"))
        .unwrap_err()
        .to_string();
    assert!(error.contains("update changed nothing"), "{error}");
    assert_shipped_baseline(&root, dest, DEVELOP_V1);
}

fn assert_shipped_baseline(root: &Path, dest: &str, shipped: &str) {
    assert_eq!(read(root, &format!(".codeflow/.baseline/{dest}")), shipped);
    let manifest: serde_json::Value =
        serde_json::from_str(&read(root, ".codeflow/manifest.json")).unwrap();
    assert_eq!(
        manifest["files"][dest]["sha256"],
        scaffold::sha256_hex(shipped.as_bytes())
    );
}

// Start at v1, conflict at v2, then retain the project edit in the v2 file.
fn resolved_update_fixture() -> (tempfile::TempDir, PathBuf, tempfile::TempDir, DirSource) {
    isolate_git();
    let (project, root) = project_dir();
    let _v1 = init_v1(&root);
    let dest = ".claude/workflows/develop.md";
    std::fs::write(
        root.join(dest),
        DEVELOP_V1.replace("step one", "step one (project)"),
    )
    .unwrap();
    let (assets, source) = fixture_assets(true);
    let report = checked_update(&source, &root, &update_opts("2.1.0")).unwrap();
    assert_eq!(action_of(&report, dest), Action::Conflicted);
    assert_shipped_baseline(&root, dest, DEVELOP_V1);
    std::fs::write(
        root.join(dest),
        DEVELOP_V2.replace("step one (improved)", "step one (project)"),
    )
    .unwrap();
    std::fs::remove_file(root.join(format!("{dest}.new"))).unwrap();
    (project, root, assets, source)
}

#[test]
fn update_resolved_conflict_merges_later_release_against_accepted_base() {
    for accept_on_same_release in [true, false] {
        for overlaps in [true, false] {
            let (_p, root, assets, source) = resolved_update_fixture();
            let dest = ".claude/workflows/develop.md";
            if accept_on_same_release {
                checked_update(&source, &root, &update_opts("2.1.0")).unwrap();
                assert_shipped_baseline(&root, dest, DEVELOP_V2);
            }
            let third = if overlaps {
                DEVELOP_V2.replace("step one (improved)", "step one (v3)")
            } else {
                DEVELOP_V2.replace("step eight", "step eight (v3)")
            };
            std::fs::write(
                assets.path().join("base/claude/workflows/develop.md"),
                &third,
            )
            .unwrap();
            let report = checked_update(&source, &root, &update_opts("2.2.0")).unwrap();
            let live = read(&root, dest);
            assert!(live.contains("step one (project)"));
            if overlaps {
                assert_eq!(action_of(&report, dest), Action::Conflicted);
                let proposal = read(&root, &format!("{dest}.new"));
                assert!(
                    proposal.contains("step one (improved)"),
                    "v2 is the conflict base: {proposal}"
                );
                assert!(proposal.contains("step one (v3)"));
                assert!(proposal.contains("step one (project)"));
                assert_shipped_baseline(&root, dest, DEVELOP_V2);
            } else {
                assert_eq!(action_of(&report, dest), Action::Merged);
                assert!(live.contains("step eight (v3)"));
                assert_shipped_baseline(&root, dest, &third);
            }
        }
    }
}

fn snapshot_files(root: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    fn visit(root: &Path, dir: &Path, files: &mut std::collections::BTreeMap<PathBuf, Vec<u8>>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let kind = entry.file_type().unwrap();
            if kind.is_dir() {
                visit(root, &entry.path(), files);
            } else if kind.is_file() {
                files.insert(
                    entry.path().strip_prefix(root).unwrap().to_path_buf(),
                    std::fs::read(entry.path()).unwrap(),
                );
            }
        }
    }
    let mut files = std::collections::BTreeMap::new();
    visit(root, root, &mut files);
    files
}

#[test]
fn update_pending_resolution_refuses_invalid_state_without_writes() {
    let dest = ".claude/workflows/develop.md";
    for case in [
        "proposal",
        "opening",
        "base",
        "separator",
        "separator_crlf",
        "closing",
        "marker_in_bytes",
        "baseline",
        "manifest",
        "pending",
        "missing",
    ] {
        for force in [false, true] {
            let (_p, root, _assets, source) = resolved_update_fixture();
            match case {
                "proposal" => {
                    std::fs::write(root.join(format!("{dest}.new")), "partly resolved proposal")
                        .unwrap();
                }
                "opening" | "base" | "separator" | "separator_crlf" | "closing" => {
                    let marker = match case {
                        "opening" => "<<<<<<< ours",
                        "base" => "||||||| base",
                        "separator" => "=======",
                        "separator_crlf" => "=======\r",
                        _ => ">>>>>>> theirs",
                    };
                    std::fs::write(root.join(dest), format!("{marker}\n{}", read(&root, dest)))
                        .unwrap();
                }
                // A byte that is not UTF-8 elsewhere in the file must not
                // hide a marker that is left.
                "marker_in_bytes" => {
                    let mut bytes = format!("<<<<<<< ours\n{}", read(&root, dest)).into_bytes();
                    bytes.extend_from_slice(b"\xff\n");
                    std::fs::write(root.join(dest), bytes).unwrap();
                }
                "baseline" => std::fs::write(
                    root.join(format!(".codeflow/.baseline/{dest}")),
                    "not shipped",
                )
                .unwrap(),
                "manifest" => {
                    let mut manifest: serde_json::Value =
                        serde_json::from_str(&read(&root, ".codeflow/manifest.json")).unwrap();
                    manifest["files"][dest]["sha256"] = "not a shipped hash".into();
                    std::fs::write(
                        root.join(".codeflow/manifest.json"),
                        serde_json::to_vec(&manifest).unwrap(),
                    )
                    .unwrap();
                }
                "pending" => std::fs::write(
                    root.join(format!(".codeflow/.pending-update/{dest}.json")),
                    "invalid json",
                )
                .unwrap(),
                "missing" => std::fs::remove_file(root.join(dest)).unwrap(),
                _ => unreachable!(),
            }
            let before = snapshot_files(&root);
            let mut opts = update_opts("2.1.0");
            opts.force = force;
            opts.diff_out = Some(root.join("update.diff"));
            let error = checked_update(&source, &root, &opts)
                .unwrap_err()
                .to_string();
            assert!(error.contains("update changed nothing"), "{case}: {error}");
            assert_eq!(snapshot_files(&root), before, "{case}, force={force}");
            // Invalid metadata is preserved; unaffected metadata remains pristine.
            if !["baseline", "manifest"].contains(&case) {
                assert_shipped_baseline(&root, dest, DEVELOP_V1);
            }
        }
    }
}

#[test]
fn update_resolution_recovers_partial_baseline_writes_and_keeps_ours() {
    let dest = ".claude/workflows/develop.md";
    for new_baseline in [false, true] {
        for new_manifest in [false, true] {
            let (_p, root, _assets, source) = resolved_update_fixture();
            // Keeping exactly the pre-update file is a valid resolution too.
            let mine = DEVELOP_V1.replace("step one", "step one (project)");
            std::fs::write(root.join(dest), &mine).unwrap();
            if new_baseline {
                std::fs::write(root.join(format!(".codeflow/.baseline/{dest}")), DEVELOP_V2)
                    .unwrap();
            }
            if new_manifest {
                let mut manifest: serde_json::Value =
                    serde_json::from_str(&read(&root, ".codeflow/manifest.json")).unwrap();
                manifest["files"][dest]["sha256"] =
                    scaffold::sha256_hex(DEVELOP_V2.as_bytes()).into();
                std::fs::write(
                    root.join(".codeflow/manifest.json"),
                    serde_json::to_vec(&manifest).unwrap(),
                )
                .unwrap();
            }
            let decision = scaffold::update::decide(&source, &root, dest, "2.1.0").unwrap();
            assert_eq!(
                decision,
                Some(scaffold::update::Decision::KeptUserModification)
            );
            let report = checked_update(&source, &root, &update_opts("2.1.0")).unwrap();
            assert_eq!(action_of(&report, dest), Action::KeptUserModified);
            assert_eq!(read(&root, dest), mine);
            assert_shipped_baseline(&root, dest, DEVELOP_V2);
            assert!(!root
                .join(format!(".codeflow/.pending-update/{dest}.json"))
                .exists());
        }
    }
}

#[cfg(unix)]
#[test]
fn update_pending_resolution_refuses_linked_metadata_without_writes() {
    let dest = ".claude/workflows/develop.md";
    for rel in [
        format!(".codeflow/.pending-update/{dest}.json"),
        format!(".codeflow/.baseline/{dest}"),
        dest.to_string(),
    ] {
        let (_p, root, _assets, source) = resolved_update_fixture();
        let outside = tempfile::tempdir().unwrap();
        let sentinel = outside.path().join("sentinel");
        let content = read(&root, &rel);
        std::fs::write(&sentinel, &content).unwrap();
        std::fs::remove_file(root.join(&rel)).unwrap();
        std::os::unix::fs::symlink(&sentinel, root.join(&rel)).unwrap();
        let before = snapshot_files(&root);
        let error = checked_update(&source, &root, &update_opts("2.1.0")).unwrap_err();
        assert!(error.to_string().contains("symlink"), "{error}");
        assert_eq!(std::fs::read_to_string(&sentinel).unwrap(), content);
        assert_eq!(snapshot_files(&root), before);
    }
}

#[test]
fn update_pending_resolution_honors_ignored_paths() {
    let (_p, root, _assets, source) = resolved_update_fixture();
    let dest = ".claude/workflows/develop.md";
    let pending = format!(".codeflow/.pending-update/{dest}.json");
    let before = read(&root, &pending);
    std::fs::write(root.join(format!("{dest}.new")), "unresolved").unwrap();
    add_scaffold_ignore(&root, &[".claude/**"]);
    let report = checked_update(&source, &root, &update_opts("2.1.0")).unwrap();
    assert_eq!(action_of(&report, dest), Action::Skipped);
    assert_eq!(read(&root, &pending), before);
    assert_eq!(read(&root, &format!("{dest}.new")), "unresolved");
    assert_shipped_baseline(&root, dest, DEVELOP_V1);
}

#[test]
fn update_conflict_writes_dot_new_and_never_clobbers() {
    isolate_git();
    let (_p, root) = project_dir();
    let _v1 = init_v1(&root);

    // User and upstream both rewrite the same line: conflict.
    let mine = read(&root, ".claude/workflows/develop.md").replace("step one", "step one (user)");
    std::fs::write(root.join(".claude/workflows/develop.md"), &mine).unwrap();

    let (_a2, assets_v2) = fixture_assets(true);
    let report = checked_update(&assets_v2, &root, &update_opts("2.1.0")).unwrap();

    assert_eq!(
        action_of(&report, ".claude/workflows/develop.md"),
        Action::Conflicted
    );
    assert!(report.has_conflicts());
    assert_eq!(
        read(&root, ".claude/workflows/develop.md"),
        mine,
        "file untouched"
    );
    // The proposal is the merge with conflict markers: the user's line and
    // the upstream line both survive for the user to resolve.
    let proposal = read(&root, ".claude/workflows/develop.md.new");
    assert!(proposal.contains("<<<<<<<"), "{proposal}");
    assert!(proposal.contains("step one (user)"), "{proposal}");
    assert!(
        DEVELOP_V2.lines().all(|l| proposal.contains(l)),
        "{proposal}"
    );
    let notes = &report
        .files
        .iter()
        .find(|f| f.dest == ".claude/workflows/develop.md")
        .unwrap()
        .notes;
    assert!(notes.iter().any(|n| n.contains(".new")));
}

#[test]
fn update_prunes_orphaned_unmodified_managed_file() {
    // An artifact removed/renamed upstream (its manifest entry gone) must be
    // pruned — the file, its baseline, and its manifest record — not left as a
    // lingering orphan that collides with a renamed replacement.
    isolate_git();
    let (_p, root) = project_dir();
    let _v1 = init_v1(&root);
    assert!(root.join(".claude/workflows/develop.md").exists());
    assert!(root
        .join(".codeflow/.baseline/.claude/workflows/develop.md")
        .exists());

    let (a2, _) = fixture_assets(true);
    drop_manifest_entry(a2.path(), ".claude/workflows/develop.md");
    let report = checked_update(&DirSource::new(a2.path()), &root, &update_opts("2.1.0")).unwrap();

    assert_eq!(
        action_of(&report, ".claude/workflows/develop.md"),
        Action::Removed
    );
    assert!(
        !root.join(".claude/workflows/develop.md").exists(),
        "orphan file removed"
    );
    assert!(
        !root
            .join(".codeflow/.baseline/.claude/workflows/develop.md")
            .exists(),
        "orphan baseline removed"
    );
    assert!(
        !root.join(".claude/workflows").exists(),
        "now-empty parent dir cleaned"
    );
    assert!(
        !read(&root, ".codeflow/manifest.json").contains(".claude/workflows/develop.md"),
        "manifest record dropped"
    );
}

#[test]
fn update_prunes_already_deleted_managed_orphan() {
    // If the orphan's file was already removed from disk, update still cleans up
    // its baseline + record and reports it removed (the NotFound branch).
    isolate_git();
    let (_p, root) = project_dir();
    let _v1 = init_v1(&root);
    std::fs::remove_file(root.join(".claude/workflows/develop.md")).unwrap();

    let (a2, _) = fixture_assets(true);
    drop_manifest_entry(a2.path(), ".claude/workflows/develop.md");
    let report = checked_update(&DirSource::new(a2.path()), &root, &update_opts("2.1.0")).unwrap();

    assert_eq!(
        action_of(&report, ".claude/workflows/develop.md"),
        Action::Removed
    );
    assert!(
        !root
            .join(".codeflow/.baseline/.claude/workflows/develop.md")
            .exists(),
        "baseline cleaned even though the file was already gone"
    );
    assert!(
        !read(&root, ".codeflow/manifest.json").contains(".claude/workflows/develop.md"),
        "record dropped"
    );
}

#[test]
fn update_keeps_user_modified_managed_orphan_unmanaged() {
    // A user-MODIFIED managed file that is dropped upstream is never deleted —
    // it is kept on disk and merely unmanaged.
    isolate_git();
    let (_p, root) = project_dir();
    let _v1 = init_v1(&root);
    std::fs::write(
        root.join(".claude/workflows/develop.md"),
        "my own workflow\n",
    )
    .unwrap();

    let (a2, _) = fixture_assets(true);
    drop_manifest_entry(a2.path(), ".claude/workflows/develop.md");
    let report = checked_update(&DirSource::new(a2.path()), &root, &update_opts("2.1.0")).unwrap();

    assert_eq!(
        action_of(&report, ".claude/workflows/develop.md"),
        Action::KeptUserModified
    );
    assert_eq!(
        read(&root, ".claude/workflows/develop.md"),
        "my own workflow\n",
        "user's file is never deleted"
    );
    assert!(
        !read(&root, ".codeflow/manifest.json").contains(".claude/workflows/develop.md"),
        "no longer managed"
    );
}

#[test]
fn update_never_deletes_user_owned_orphan() {
    // A user-owned file dropped upstream is kept (never codeflow's to delete),
    // just unmanaged.
    isolate_git();
    let (_p, root) = project_dir();
    let _v1 = init_v1(&root);
    assert!(root.join("docs/product.md").exists());

    let (a2, _) = fixture_assets(true);
    drop_manifest_entry(a2.path(), "docs/product.md");
    let report = checked_update(&DirSource::new(a2.path()), &root, &update_opts("2.1.0")).unwrap();

    assert_eq!(action_of(&report, "docs/product.md"), Action::Skipped);
    assert!(
        root.join("docs/product.md").exists(),
        "user-owned file kept"
    );
    assert!(
        !read(&root, ".codeflow/manifest.json").contains("docs/product.md"),
        "no longer managed"
    );
}

#[test]
fn update_keeps_user_modified_file_when_upstream_unchanged() {
    isolate_git();
    let (_p, root) = project_dir();
    let assets_v1_dir = init_v1(&root);

    let mine = read(&root, ".claude/workflows/develop.md").replace("step two", "step two (mine)");
    std::fs::write(root.join(".claude/workflows/develop.md"), &mine).unwrap();

    // Same assets, same version: nothing upstream changed.
    let report = checked_update(
        &DirSource::new(assets_v1_dir.path()),
        &root,
        &update_opts("2.0.0"),
    )
    .unwrap();
    assert_eq!(
        action_of(&report, ".claude/workflows/develop.md"),
        Action::KeptUserModified
    );
    assert_eq!(read(&root, ".claude/workflows/develop.md"), mine);
}

#[test]
fn update_regenerates_agents_region_round_trip() {
    isolate_git();
    let (_p, root) = project_dir();
    let _v1 = init_v1(&root);

    // User wraps the managed block with their own content.
    let agents = read(&root, "AGENTS.md");
    std::fs::write(
        root.join("AGENTS.md"),
        format!("PREFACE BY USER\n\n{agents}\nAPPENDIX BY USER\n"),
    )
    .unwrap();

    let (_a2, assets_v2) = fixture_assets(true);
    let report = checked_update(&assets_v2, &root, &update_opts("2.1.0")).unwrap();
    assert_eq!(action_of(&report, "AGENTS.md"), Action::Changed);

    let updated = read(&root, "AGENTS.md");
    assert!(updated.starts_with("PREFACE BY USER"));
    assert!(updated.ends_with("APPENDIX BY USER\n"));
    assert!(updated.contains("rules v2 for proj"));
    assert!(updated.contains("extra rule"));
    assert!(!updated.contains("rules v1"));
    assert!(updated.contains("scaffold=2.1.0"));

    // Round-trip: a second identical update is a no-op.
    let report = checked_update(&assets_v2, &root, &update_opts("2.1.0")).unwrap();
    assert_eq!(action_of(&report, "AGENTS.md"), Action::Unchanged);
    assert_eq!(read(&root, "AGENTS.md"), updated);
}

#[test]
fn update_settings_merge_preserves_foreign_keys() {
    isolate_git();
    let (_p, root) = project_dir();
    let _v1 = init_v1(&root);

    // User adds their own keys and hooks after init.
    let mut settings: serde_json::Value =
        serde_json::from_str(&read(&root, ".claude/settings.json")).unwrap();
    settings["model"] = "opus".into();
    settings["hooks"]["PreToolUse"][0]["hooks"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({"type": "command", "command": "./mine.sh"}));
    settings["sandbox"]["filesystem"]["allowRead"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!("~/project-owned-reference"));
    std::fs::write(
        root.join(".claude/settings.json"),
        serde_json::to_string_pretty(&settings).unwrap(),
    )
    .unwrap();

    let (_a2, assets_v2) = fixture_assets(true);
    let report = checked_update(&assets_v2, &root, &update_opts("2.1.0")).unwrap();
    assert_eq!(action_of(&report, ".claude/settings.json"), Action::Merged);

    let after: serde_json::Value =
        serde_json::from_str(&read(&root, ".claude/settings.json")).unwrap();
    assert_eq!(after["model"], "opus");
    let hooks = after["hooks"]["PreToolUse"][0]["hooks"].as_array().unwrap();
    assert!(hooks.iter().any(|h| h["command"] == "./mine.sh"));
    assert!(hooks
        .iter()
        .any(|h| h["command"] == "codeflow hook git-guard"));
    assert_eq!(
        after["hooks"]["SessionStart"][0]["hooks"][0]["command"], "codeflow hook session-orient",
        "new v2 hook arrived"
    );
    let deny = after["permissions"]["deny"].as_array().unwrap();
    assert!(
        deny.iter().any(|d| d == "Read(**/*.pem)"),
        "new v2 deny rule arrived"
    );
    let allow_read = after["sandbox"]["filesystem"]["allowRead"]
        .as_array()
        .unwrap();
    assert!(allow_read
        .iter()
        .any(|entry| entry == "~/.claude/plugins/cache"));
    assert!(allow_read
        .iter()
        .any(|entry| entry == "~/project-owned-reference"));
    assert!(!allow_read.iter().any(|entry| entry == "~/.claude/plugins"));
}

#[test]
fn update_adds_new_policy_keys_without_mutating_user_values() {
    isolate_git();
    let (_p, root) = project_dir();
    let _v1 = init_v1(&root);

    // User flips a value and deletes a key they do not want.
    let mut policy: serde_json::Value =
        serde_json::from_str(&read(&root, ".codeflow/policy.json")).unwrap();
    policy["git"]["commit_format"] = "warn".into();
    policy["git"]
        .as_object_mut()
        .unwrap()
        .remove("test_gate_on_push");
    std::fs::write(
        root.join(".codeflow/policy.json"),
        serde_json::to_string_pretty(&policy).unwrap(),
    )
    .unwrap();

    let (_a2, assets_v2) = fixture_assets(true);
    let report = checked_update(&assets_v2, &root, &update_opts("2.1.0")).unwrap();
    assert_eq!(
        action_of(&report, ".codeflow/policy.json"),
        Action::KeysAdded
    );

    let after: serde_json::Value =
        serde_json::from_str(&read(&root, ".codeflow/policy.json")).unwrap();
    assert_eq!(
        after["git"]["commit_format"], "warn",
        "user value never mutated"
    );
    assert!(
        after["git"].get("test_gate_on_push").is_none(),
        "user deletion respected"
    );
    assert_eq!(after["git"]["new_gate"], "warn", "new default key added");
    assert_eq!(after["recall"]["share"], false, "new section added");
    assert_eq!(after["schema_version"], 2, "schema_version advanced");
    let notes = &report
        .files
        .iter()
        .find(|f| f.dest == ".codeflow/policy.json")
        .unwrap()
        .notes;
    assert!(notes.iter().any(|n| n.contains("git.new_gate")));
}

#[test]
fn update_moves_test_gate_on_push_at_the_old_default_and_recommends_block() {
    // T132-4 as amended by ADR-0075 (TSK-171 AC-7): a value still equal to
    // the old shipped default moves to the new one, reported; a value that
    // differs from both is kept and the new default recommended.
    isolate_git();
    for (value, expected, note) in [
        (
            "warn",
            "block",
            Some("moved git.test_gate_on_push to \"block\""),
        ),
        (
            "off",
            "off",
            Some("kept the project's git.test_gate_on_push"),
        ),
        (
            "allow",
            "allow",
            Some("kept the project's git.test_gate_on_push"),
        ),
        ("block", "block", None),
    ] {
        let (_p, root) = project_dir();
        let _v1 = init_v1(&root);
        let mut policy: serde_json::Value =
            serde_json::from_str(&read(&root, ".codeflow/policy.json")).unwrap();
        policy["git"]["test_gate_on_push"] = value.into();
        std::fs::write(
            root.join(".codeflow/policy.json"),
            serde_json::to_string_pretty(&policy).unwrap(),
        )
        .unwrap();

        let (_a2, assets_v2) = fixture_assets(true);
        let report = checked_update(&assets_v2, &root, &update_opts("2.1.0")).unwrap();

        let after: serde_json::Value =
            serde_json::from_str(&read(&root, ".codeflow/policy.json")).unwrap();
        assert_eq!(after["git"]["test_gate_on_push"], expected, "{value}");
        let notes = &report
            .files
            .iter()
            .find(|f| f.dest == ".codeflow/policy.json")
            .unwrap()
            .notes;
        let found = notes.iter().find(|n| n.contains("git.test_gate_on_push"));
        assert_eq!(found.is_some(), note.is_some(), "{value}: {notes:?}");
        if let (Some(found), Some(note)) = (found, note) {
            assert!(found.starts_with(note), "{found}");
        }
    }
}

#[test]
fn update_removes_the_deprecated_human_authorization_key() {
    // TSK-137: an adopter file from before the removal carries the inert key;
    // update deletes it and says so, and keeps every other value.
    isolate_git();
    let (_p, root) = project_dir();
    let _v1 = init_v1(&root);
    let mut policy: serde_json::Value =
        serde_json::from_str(&read(&root, ".codeflow/policy.json")).unwrap();
    policy["human_authorization"] = "none".into();
    policy["security"] = serde_json::json!({
        "headless_opt_in": {"families": ["codex"], "reason": "CI"},
        "headless_peer_runs": "warn"
    });
    policy["git"]["commit_format"] = "warn".into();
    std::fs::write(
        root.join(".codeflow/policy.json"),
        serde_json::to_string_pretty(&policy).unwrap(),
    )
    .unwrap();

    let (_a2, assets_v2) = fixture_assets(true);
    let report = checked_update(&assets_v2, &root, &update_opts("2.1.0")).unwrap();

    let after: serde_json::Value =
        serde_json::from_str(&read(&root, ".codeflow/policy.json")).unwrap();
    assert!(after.get("human_authorization").is_none(), "{after}");
    assert!(
        after["security"].get("headless_opt_in").is_none(),
        "{after}"
    );
    assert_eq!(after["security"]["headless_peer_runs"], "warn");
    assert!(codeflow_core::hooks::policy_schema::deprecation_warnings(&root).is_empty());
    assert_eq!(after["git"]["commit_format"], "warn", "other values kept");
    let notes = &report
        .files
        .iter()
        .find(|f| f.dest == ".codeflow/policy.json")
        .unwrap()
        .notes;
    assert!(
        notes
            .iter()
            .any(|n| n == "removed deprecated key security.headless_opt_in"),
        "{notes:?}"
    );
    assert!(
        notes
            .iter()
            .any(|n| n == "removed deprecated key human_authorization"),
        "{notes:?}"
    );
}

#[test]
fn update_reinstalls_missing_managed_file() {
    isolate_git();
    let (_p, root) = project_dir();
    let assets_dir = init_v1(&root);

    std::fs::remove_file(root.join(".claude/workflows/develop.md")).unwrap();
    let report = checked_update(
        &DirSource::new(assets_dir.path()),
        &root,
        &update_opts("2.0.0"),
    )
    .unwrap();
    assert_eq!(
        action_of(&report, ".claude/workflows/develop.md"),
        Action::Added
    );
    assert_eq!(read(&root, ".claude/workflows/develop.md"), DEVELOP_V1);
}

/// Appends a `[scaffold] ignore = [...]` opt-out to an initialized project.toml.
fn add_scaffold_ignore(root: &Path, globs: &[&str]) {
    let list = globs
        .iter()
        .map(|g| format!("\"{g}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let mut toml = read(root, ".codeflow/project.toml");
    toml.push_str("\n[scaffold]\nignore = [");
    toml.push_str(&list);
    toml.push_str("]\n");
    std::fs::write(root.join(".codeflow/project.toml"), toml).unwrap();
}

#[test]
fn update_ignore_glob_keeps_deleted_managed_file_deleted() {
    // A managed file the user deleted, matched by `[scaffold] ignore`, must NOT
    // be resurrected by update — and the opt-out survives update's rewrite of
    // project.toml.
    isolate_git();
    let (_p, root) = project_dir();
    let _v1 = init_v1(&root);
    add_scaffold_ignore(&root, &[".claude/**"]);

    std::fs::remove_file(root.join(".claude/workflows/develop.md")).unwrap();

    let (_a2, assets_v2) = fixture_assets(true);
    let report = checked_update(&assets_v2, &root, &update_opts("2.1.0")).unwrap();

    assert_eq!(
        action_of(&report, ".claude/workflows/develop.md"),
        Action::Skipped,
        "ignored file reported as skipped, not added"
    );
    assert!(
        !root.join(".claude/workflows/develop.md").exists(),
        "ignored managed file must stay deleted"
    );
    // The user-owned opt-out round-trips through update's project.toml rewrite.
    let toml = read(&root, ".codeflow/project.toml");
    assert!(
        toml.contains("[scaffold]") && toml.contains(".claude/**"),
        "opt-out preserved"
    );
}

#[test]
fn update_ignore_glob_past_the_matcher_bound_still_opts_out() {
    // TSK-1258: an opt-out whose glob the matcher cannot finish inside its
    // bound (here a 1,100-star tail) must keep the file unmanaged. Reading the
    // bound hit as "no match" let update resurrect a file the user deleted.
    isolate_git();
    let (_p, root) = project_dir();
    let _v1 = init_v1(&root);
    let long_glob = format!(".claude/{}", "*".repeat(1100));
    add_scaffold_ignore(&root, &[long_glob.as_str()]);

    std::fs::remove_file(root.join(".claude/workflows/develop.md")).unwrap();

    let (_a2, assets_v2) = fixture_assets(true);
    let report = checked_update(&assets_v2, &root, &update_opts("2.1.0")).unwrap();

    assert_eq!(
        action_of(&report, ".claude/workflows/develop.md"),
        Action::Skipped,
        "a glob past the bound still opts the file out"
    );
    assert!(
        !root.join(".claude/workflows/develop.md").exists(),
        "an opted-out file must not be resurrected"
    );
}

#[test]
fn update_ignore_glob_leaves_non_matching_files_managed() {
    // A managed file OUTSIDE the ignore globs still upgrades normally — the
    // opt-out is scoped to matching paths only.
    isolate_git();
    let (_p, root) = project_dir();
    let _v1 = init_v1(&root);
    add_scaffold_ignore(&root, &[".codex/**"]);

    let (_a2, assets_v2) = fixture_assets(true);
    let report = checked_update(&assets_v2, &root, &update_opts("2.1.0")).unwrap();

    assert_eq!(
        action_of(&report, ".claude/workflows/develop.md"),
        Action::Changed,
        "non-ignored managed file still regenerates"
    );
    assert_eq!(read(&root, ".claude/workflows/develop.md"), DEVELOP_V2);
}

#[test]
fn update_ignore_glob_does_not_prune_ignored_orphan() {
    // A file upstream stopped shipping (an orphan) that also matches an ignore
    // glob must NOT be pruned or reported as orphaned — the user opted out.
    isolate_git();
    let (_p, root) = project_dir();
    let _v1 = init_v1(&root);
    add_scaffold_ignore(&root, &[".claude/**"]);

    let (a2, _) = fixture_assets(true);
    drop_manifest_entry(a2.path(), ".claude/workflows/develop.md");
    let report = checked_update(&DirSource::new(a2.path()), &root, &update_opts("2.1.0")).unwrap();

    assert_eq!(
        report.count(Action::Removed),
        0,
        "ignored orphan not pruned"
    );
    assert!(
        root.join(".claude/workflows/develop.md").exists(),
        "ignored orphan file kept on disk"
    );
    assert!(
        !report
            .files
            .iter()
            .any(|f| f.dest == ".claude/workflows/develop.md" && f.action == Action::Removed),
        "ignored orphan never reported as removed"
    );
}

#[test]
fn update_requires_initialized_project() {
    isolate_git();
    let (_a, assets) = fixture_assets(false);
    let (_p, root) = project_dir();
    let err = checked_update(&assets, &root, &update_opts("2.0.0")).unwrap_err();
    assert!(err.to_string().contains("codeflow init"));
}

#[cfg(unix)]
#[test]
fn update_diff_output_ignores_planted_temporary_link() {
    isolate_git();
    let (_p, root) = project_dir();
    let _v1 = init_v1(&root);
    let (_a2, assets_v2) = fixture_assets(true);
    let outside = tempfile::tempdir().unwrap();
    let sentinel = outside.path().join("sentinel");
    std::fs::write(&sentinel, b"unchanged").unwrap();
    let planted = root.join("update.tmp");
    std::os::unix::fs::symlink(&sentinel, &planted).unwrap();
    let mut options = update_opts("2.1.0");
    options.diff_out = Some(root.join("update.diff"));

    checked_update(&assets_v2, &root, &options).unwrap();

    assert_eq!(std::fs::read(&sentinel).unwrap(), b"unchanged");
    assert!(std::fs::symlink_metadata(planted).unwrap().is_symlink());
    assert!(std::fs::read_to_string(root.join("update.diff"))
        .unwrap()
        .contains("+ step one (improved)"));
}

#[test]
fn update_writes_diff_file() {
    isolate_git();
    let (_p, root) = project_dir();
    let _v1 = init_v1(&root);

    let (_a2, assets_v2) = fixture_assets(true);
    let diff_path = root.join("update.diff");
    let mut options = update_opts("2.1.0");
    options.diff_out = Some(diff_path.clone());
    checked_update(&assets_v2, &root, &options).unwrap();

    let diff = std::fs::read_to_string(&diff_path).unwrap();
    assert!(diff.contains("=== .claude/workflows/develop.md"));
    assert!(diff.contains("+ step one (improved)"));
}

// --- version skew -------------------------------------------------------------

#[test]
fn version_skew_warns_when_behind_only() {
    isolate_git();
    let (_p, root) = project_dir();
    let _v1 = init_v1(&root); // records scaffold_version 2.0.0

    let warning = scaffold::version_skew_warning(&root, "2.1.0").expect("warns when behind");
    assert!(warning.contains("2.0.0"));
    assert!(warning.contains("2.1.0"));
    assert!(warning.contains("codeflow update"));
    assert!(scaffold::version_skew_warning(&root, "2.0.0").is_none());

    // Uninitialized directory: silent.
    let (_q, other) = project_dir();
    assert!(scaffold::version_skew_warning(&other, "2.1.0").is_none());
}

// --- work records (SPC-013 R-81, R-83) ---------------------------------------

fn set_policy_key(root: &Path, key: &str, value: &str) {
    let mut policy: serde_json::Value =
        serde_json::from_str(&read(root, ".codeflow/policy.json")).unwrap();
    policy["git"][key] = value.into();
    std::fs::write(
        root.join(".codeflow/policy.json"),
        serde_json::to_string_pretty(&policy).unwrap(),
    )
    .unwrap();
}

/// The v2 fixture assets with `git.work_records` in the shipped default.
fn assets_shipping_work_records() -> (tempfile::TempDir, DirSource) {
    let (dir, _) = fixture_assets(true);
    let path = dir.path().join("base/policy.json");
    let mut policy: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    policy["git"]["work_records"] = "block".into();
    std::fs::write(&path, serde_json::to_string_pretty(&policy).unwrap()).unwrap();
    let source = DirSource::new(dir.path());
    (dir, source)
}

#[test]
fn update_preserves_every_work_records_value_including_the_default() {
    isolate_git();
    for (value, expected) in [("block", "block"), ("warn", "warn"), ("off", "warn")] {
        let (_p, root) = project_dir();
        let _v1 = init_v1(&root);
        set_policy_key(&root, "work_records", value);
        set_policy_key(&root, "commit_format", "block");
        let (_a2, assets) = assets_shipping_work_records();
        let report = checked_update(&assets, &root, &update_opts("2.1.0")).unwrap();
        let after: serde_json::Value =
            serde_json::from_str(&read(&root, ".codeflow/policy.json")).unwrap();
        assert_eq!(after["git"]["work_records"], expected, "from {value}");
        assert_eq!(
            after["git"]["commit_format"], "block",
            "a default-equal value is kept"
        );
        let notes = &report
            .files
            .iter()
            .find(|f| f.dest == ".codeflow/policy.json")
            .unwrap()
            .notes;
        assert_eq!(
            notes.iter().any(|n| n.contains("rewritten to `warn`")),
            value == "off",
            "{notes:?}"
        );
    }
}

/// TSK-133 AC-4: `codeflow update` adds `git.work_planning` at the shipped
/// default, `warn`, when the project has none, and keeps a value the
/// project set, the default included.
#[test]
fn update_adds_work_planning_and_keeps_an_explicit_level() {
    isolate_git();
    for (value, expected) in [
        (None, "warn"),
        (Some("warn"), "warn"),
        (Some("block"), "block"),
    ] {
        let (_p, root) = project_dir();
        let _v1 = init_v1(&root);
        if let Some(value) = value {
            set_policy_key(&root, "work_planning", value);
        }
        let (dir, _) = fixture_assets(true);
        let path = dir.path().join("base/policy.json");
        let mut shipped: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        shipped["git"]["work_planning"] = "warn".into();
        std::fs::write(&path, serde_json::to_string_pretty(&shipped).unwrap()).unwrap();
        let assets = DirSource::new(dir.path());
        checked_update(&assets, &root, &update_opts("2.1.0")).unwrap();
        let after: serde_json::Value =
            serde_json::from_str(&read(&root, ".codeflow/policy.json")).unwrap();
        assert_eq!(after["git"]["work_planning"], expected, "from {value:?}");
    }
}

/// TSK-170 AC-5: `codeflow update` adds `git.conflict_markers` at the
/// shipped default, `block`, reports the added key, and keeps a level the
/// project set.
#[test]
fn update_adds_conflict_markers_and_reports_it() {
    isolate_git();
    let real: serde_json::Value =
        serde_json::from_str(include_str!("../../../assets/base/policy.json")).unwrap();
    assert_eq!(real["git"]["conflict_markers"], "block");
    for (value, expected) in [(None, "block"), (Some("warn"), "warn")] {
        let (_p, root) = project_dir();
        let _v1 = init_v1(&root);
        if let Some(value) = value {
            set_policy_key(&root, "conflict_markers", value);
        }
        let (dir, _) = fixture_assets(true);
        let path = dir.path().join("base/policy.json");
        let mut shipped: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        shipped["git"]["conflict_markers"] = real["git"]["conflict_markers"].clone();
        std::fs::write(&path, serde_json::to_string_pretty(&shipped).unwrap()).unwrap();
        let assets = DirSource::new(dir.path());
        let report = checked_update(&assets, &root, &update_opts("2.1.0")).unwrap();
        let after: serde_json::Value =
            serde_json::from_str(&read(&root, ".codeflow/policy.json")).unwrap();
        assert_eq!(after["git"]["conflict_markers"], expected, "from {value:?}");
        let notes = &report
            .files
            .iter()
            .find(|f| f.dest == ".codeflow/policy.json")
            .unwrap()
            .notes;
        assert_eq!(
            notes
                .iter()
                .any(|n| n.contains("added key git.conflict_markers")),
            value.is_none(),
            "{notes:?}"
        );
    }
}

#[test]
fn update_records_the_work_records_baseline_once_for_existing_records() {
    isolate_git();
    let (_p, root) = project_dir();
    let _v1 = init_v1(&root);
    let (_a2, assets) = fixture_assets(true);
    checked_update(&assets, &root, &update_opts("2.1.0")).unwrap();
    assert!(
        !read(&root, ".codeflow/project.toml").contains("work_records_baseline"),
        "a project without records gets no baseline"
    );

    std::fs::create_dir_all(root.join("project-management/tasks")).unwrap();
    std::fs::write(
        root.join("project-management/tasks/TSK-001.md"),
        "---\nid: TSK-001\ntitle: t\nstatus: complete\nwork_type: feat\n---\n",
    )
    .unwrap();
    git(&root, &["config", "user.name", "Scaffold fixture"]);
    git(&root, &["config", "user.email", "scaffold@example.test"]);
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "chore: add a record"]);
    let head = git(&root, &["rev-parse", "HEAD"]);
    let report = checked_update(&assets, &root, &update_opts("2.2.0")).unwrap();
    let state = read(&root, ".codeflow/project.toml");
    assert!(
        state.contains(&format!("work_records_baseline = \"{head}\"")),
        "{state}"
    );
    assert!(report
        .notes
        .iter()
        .any(|n| n.contains("work_records_baseline")));

    git(
        &root,
        &["commit", "-q", "--allow-empty", "-m", "chore: later"],
    );
    checked_update(&assets, &root, &update_opts("2.3.0")).unwrap();
    assert!(
        read(&root, ".codeflow/project.toml").contains(&head),
        "a recorded baseline is never moved"
    );
}

// --- the Outcome adoption marker (TSK-435) -----------------------------------

/// The marker's `commit` and `uids`, or `None` when it is absent.
fn outcome_marker(root: &Path) -> Option<(Option<String>, Vec<String>)> {
    let state: toml::Table = toml::from_str(&read(root, ".codeflow/project.toml")).unwrap();
    let uids = state.get("outcome_present_uids")?;
    let commit = state
        .get("outcome_required_since")
        .and_then(toml::Value::as_str)
        .map(str::to_string);
    let uids = uids
        .as_array()
        .unwrap()
        .iter()
        .map(|uid| uid.as_str().unwrap().to_string())
        .collect();
    Some((commit, uids))
}

/// AC-3, AC-6: a fresh init lists no record, so every record the project
/// creates must state its Outcome; the first update of a project made by
/// an older release lists every task and epic record in its working tree,
/// committed or not, at its HEAD, and a later update never moves it.
#[test]
fn update_writes_the_outcome_marker_once_listing_present_records() {
    isolate_git();
    let (_p, root) = project_dir();
    let _v1 = init_v1(&root);
    let (_, fresh) = outcome_marker(&root).expect("a fresh init writes the marker");
    assert!(fresh.is_empty(), "{fresh:?}");

    // A project the previous release made has no marker.
    let mut state: toml::Table = toml::from_str(&read(&root, ".codeflow/project.toml")).unwrap();
    state.remove("outcome_present_uids");
    state.remove("outcome_required_since");
    std::fs::write(
        root.join(".codeflow/project.toml"),
        toml::to_string(&state).unwrap(),
    )
    .unwrap();
    let record = |dir: &str, id: &str, uid: &str, status: &str| {
        std::fs::create_dir_all(root.join(dir)).unwrap();
        std::fs::write(
            root.join(dir).join(format!("{id}.md")),
            format!(
                "---\nid: {id}\nuid: {uid}\ntitle: t\nstatus: {status}\nwork_type: feat\n---\n"
            ),
        )
        .unwrap();
    };
    let closed = "11111111-1111-4111-8111-111111111111";
    let open = "22222222-2222-4222-8222-222222222222";
    let morning = "33333333-3333-4333-8333-333333333333";
    record("project-management/tasks", "TSK-001", closed, "complete");
    record("project-management/epics", "EPC-001", open, "in_progress");
    git(&root, &["config", "user.name", "Scaffold fixture"]);
    git(&root, &["config", "user.email", "scaffold@example.test"]);
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "chore: add records"]);
    let head = git(&root, &["rev-parse", "HEAD"]);
    // Made the same morning by the older release and not yet committed.
    record("project-management/tasks", "TSK-002", morning, "todo");

    let (_a2, assets) = fixture_assets(true);
    let report = checked_update(&assets, &root, &update_opts("2.2.0")).unwrap();
    let (commit, mut uids) = outcome_marker(&root).expect("update writes the marker");
    uids.sort();
    assert_eq!(commit.as_deref(), Some(head.as_str()));
    assert_eq!(uids, [closed, open, morning]);
    assert!(
        report
            .notes
            .iter()
            .any(|n| n.contains("outcome_present_uids") && n.contains("3 present")),
        "{:?}",
        report.notes
    );

    record(
        "project-management/tasks",
        "TSK-003",
        "44444444-4444-4444-8444-444444444444",
        "todo",
    );
    checked_update(&assets, &root, &update_opts("2.3.0")).unwrap();
    let (again, mut kept) = outcome_marker(&root).unwrap();
    kept.sort();
    assert_eq!(
        (again, kept),
        (commit, uids),
        "a written marker is never moved"
    );
}

// --- product paths (SPC-013 R-70, R-114; TSK-104) ---------------------------

fn product_paths(root: &Path) -> serde_json::Value {
    let policy: serde_json::Value =
        serde_json::from_str(&read(root, ".codeflow/policy.json")).unwrap();
    policy["git"]["product_paths"].clone()
}

/// Remove `git.product_paths` from the policy and its shipped baseline, as a
/// project installed before the key existed has it.
fn drop_product_paths(root: &Path) {
    for path in [
        root.join(".codeflow/policy.json"),
        root.join(".codeflow/.baseline/.codeflow/policy.json"),
    ] {
        let mut policy: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        policy["git"]
            .as_object_mut()
            .unwrap()
            .remove("product_paths");
        std::fs::write(&path, serde_json::to_string_pretty(&policy).unwrap()).unwrap();
    }
}

#[test]
fn init_writes_the_product_paths_of_the_detected_stack() {
    isolate_git();
    for (marker, stack) in [
        (Some("Cargo.toml"), "rust"),
        (Some("package.json"), "node"),
        (Some("pyproject.toml"), "python"),
        (None, "unset"),
    ] {
        let (_p, root) = project_dir();
        if let Some(file) = marker {
            std::fs::write(root.join(file), "").unwrap();
        }
        let (_a, assets) = fixture_assets(false);
        scaffold::init(&assets, &root, &opts(None, "2.0.0")).unwrap();
        let expected: Vec<&str> =
            codeflow_core::workgraph::classify::stack_product_paths(stack).to_vec();
        assert_eq!(product_paths(&root), serde_json::json!(expected), "{stack}");
    }
}

#[test]
fn update_adds_product_paths_once_and_keeps_a_project_value() {
    isolate_git();
    let (_p, root) = project_dir();
    std::fs::write(root.join("Cargo.toml"), "").unwrap();
    let _v1 = init_v1(&root);
    drop_product_paths(&root);

    let (_a2, assets) = fixture_assets(true);
    let report = checked_update(&assets, &root, &update_opts("2.1.0")).unwrap();
    assert_eq!(
        product_paths(&root),
        serde_json::json!(["src/**", "crates/**", "build.rs"])
    );
    let notes = &report
        .files
        .iter()
        .find(|f| f.dest == ".codeflow/policy.json")
        .unwrap()
        .notes;
    assert!(
        notes.iter().any(|n| n.contains("git.product_paths")),
        "{notes:?}"
    );

    let mut policy: serde_json::Value =
        serde_json::from_str(&read(&root, ".codeflow/policy.json")).unwrap();
    policy["git"]["product_paths"] = serde_json::json!(["engine/**"]);
    std::fs::write(
        root.join(".codeflow/policy.json"),
        serde_json::to_string_pretty(&policy).unwrap(),
    )
    .unwrap();
    checked_update(&assets, &root, &update_opts("2.2.0")).unwrap();
    assert_eq!(product_paths(&root), serde_json::json!(["engine/**"]));
}

// --- headless peer runs (TSK-136) --------------------------------------------

fn headless_level(root: &Path) -> serde_json::Value {
    let policy: serde_json::Value =
        serde_json::from_str(&read(root, ".codeflow/policy.json")).unwrap();
    policy["security"]["headless_peer_runs"].clone()
}

#[test]
fn update_adds_headless_peer_runs_at_warn_and_keeps_an_explicit_level() {
    isolate_git();
    let (_p, root) = project_dir();
    let _v1 = init_v1(&root);
    // Installed before the key existed; the next release ships it at warn,
    // as `assets/base/policy.json` does.
    assert!(headless_level(&root).is_null());
    let (a2, assets) = fixture_assets(true);
    let shipped = a2.path().join("base/policy.json");
    let mut policy: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&shipped).unwrap()).unwrap();
    policy["security"] = serde_json::json!({"headless_peer_runs": "warn"});
    std::fs::write(&shipped, serde_json::to_string_pretty(&policy).unwrap()).unwrap();

    checked_update(&assets, &root, &update_opts("2.1.0")).unwrap();
    assert_eq!(headless_level(&root), "warn");

    for (version, level) in [("2.2.0", "block"), ("2.3.0", "off")] {
        let mut policy: serde_json::Value =
            serde_json::from_str(&read(&root, ".codeflow/policy.json")).unwrap();
        policy["security"]["headless_peer_runs"] = level.into();
        std::fs::write(
            root.join(".codeflow/policy.json"),
            serde_json::to_string_pretty(&policy).unwrap(),
        )
        .unwrap();
        checked_update(&assets, &root, &update_opts(version)).unwrap();
        assert_eq!(headless_level(&root), level, "{version}");
    }
}

/// TSK-140 AC-14: `init` writes the release rule's adoption marker and no
/// transition table; `update` adds the marker to a project that lacks it,
/// keeps a value already written, and never writes a table.
#[test]
fn init_and_update_write_the_adoption_marker_and_never_a_table() {
    isolate_git();
    let tables = ["release_rule_baseline", "release_records_baseline"];
    let (_p, root) = project_dir();
    let _v1 = init_v1(&root);
    let state = read(&root, ".codeflow/project.toml");
    assert!(state.contains("release_rules = 1"), "init: {state}");
    for table in tables {
        assert!(!state.contains(table), "init wrote {table}: {state}");
    }

    // A project from before the rule: no marker until update brings it.
    let without = state.replace("release_rules = 1\n", "");
    std::fs::write(root.join(".codeflow/project.toml"), &without).unwrap();
    let (_a2, assets) = fixture_assets(true);
    checked_update(&assets, &root, &update_opts("2.1.0")).unwrap();
    let state = read(&root, ".codeflow/project.toml");
    assert!(state.contains("release_rules = 1"), "update: {state}");
    for table in tables {
        assert!(!state.contains(table), "update wrote {table}: {state}");
    }

    // Written once: update never rewrites a value it finds.
    std::fs::write(
        root.join(".codeflow/project.toml"),
        state.replace("release_rules = 1", "release_rules = 2"),
    )
    .unwrap();
    checked_update(&assets, &root, &update_opts("2.2.0")).unwrap();
    let state = read(&root, ".codeflow/project.toml");
    assert!(state.contains("release_rules = 2"), "kept: {state}");
}

/// TSK-323: a fresh `init` marks a new scaffold so the default size limit
/// refuses; `update` never writes the mark, keeps one already written, and
/// reports how a project without it opts in.
#[test]
fn init_marks_a_new_scaffold_for_the_size_rule_and_update_never_does() {
    isolate_git();
    let (_p, root) = project_dir();
    let _v1 = init_v1(&root);
    let state = read(&root, ".codeflow/project.toml");
    assert!(
        state.contains("file_size_rule = \"refuse\""),
        "init: {state}"
    );

    // A project from before the rule: update reports and adds nothing.
    let without = state.replace("file_size_rule = \"refuse\"\n", "");
    std::fs::write(root.join(".codeflow/project.toml"), &without).unwrap();
    let (_a2, assets) = fixture_assets(true);
    let report = checked_update(&assets, &root, &update_opts("2.1.0")).unwrap();
    let state = read(&root, ".codeflow/project.toml");
    assert!(!state.contains("file_size_rule"), "update: {state}");
    let shown = report.shown().to_string();
    assert!(
        shown.contains("file size rule: files over 1 MiB"),
        "{shown}"
    );

    // A new scaffold keeps its mark through update, with no report line.
    std::fs::write(
        root.join(".codeflow/project.toml"),
        format!("{state}file_size_rule = \"refuse\"\n"),
    )
    .unwrap();
    let report = checked_update(&assets, &root, &update_opts("2.2.0")).unwrap();
    assert!(read(&root, ".codeflow/project.toml").contains("file_size_rule = \"refuse\""));
    assert!(!report.shown().to_string().contains("file size rule"));
}

/// A project that added steps before the secret scan, in a workflow
/// customised before TSK-210, keeps them through the 3-way merge of the new
/// shipped workflow. Update keeps them as written and warns on every run
/// until they move, since such a step can steer the scan's environment. A
/// step that only mentions gitleaks, such as a canary or an install, is one
/// of them, never taken for the scan itself.
#[test]
fn update_warns_about_a_kept_step_before_the_secret_scan() {
    const SETUP: &str = "      - name: setup\n        run: ./scripts/setup.sh\n";
    const CANARY: &str = "      - name: canary\n        \
                          run: sh scripts/check-gitleaks-allowlist.sh \"$RUNNER_TEMP/gitleaks\"\n";
    const INSTALL: &str =
        "      - run: curl -sSfL https://example.invalid/gitleaks.tar.gz | tar -xz gitleaks\n";
    let layouts = [
        (vec![SETUP], "step 2"),
        (vec![CANARY, SETUP], "step 2, step 3"),
        (vec![INSTALL, SETUP], "step 2, step 3"),
        (vec![SETUP, CANARY], "step 2, step 3"),
    ];
    for (steps, named) in layouts {
        kept_steps_are_warned_about(&steps.concat(), named);
    }
}

#[test]
fn update_preserves_project_workflow_timeouts() {
    const SHIPPED: &str = include_str!("../../../assets/base/ci/codeflow-ci.yml");
    const WORKFLOW: &str = ".github/workflows/codeflow-ci.yml";
    isolate_git();
    let (_p, root) = project_dir();
    let (a1, _) = fixture_assets(false);
    let earlier = SHIPPED.replace("GITLEAKS_VERSION=8.30.1", "GITLEAKS_VERSION=8.30.0");
    assert_ne!(earlier, SHIPPED);
    std::fs::write(a1.path().join("base/ci/codeflow-ci.yml"), &earlier).unwrap();
    scaffold::init(&DirSource::new(a1.path()), &root, &opts(None, "2.0.0")).unwrap();
    let mine = read(&root, WORKFLOW).replace("timeout-minutes: 45", "timeout-minutes: 60");
    assert_ne!(mine, read(&root, WORKFLOW));
    std::fs::write(root.join(WORKFLOW), mine).unwrap();

    let (a2, _) = fixture_assets(true);
    std::fs::write(a2.path().join("base/ci/codeflow-ci.yml"), SHIPPED).unwrap();
    let report = checked_update(&DirSource::new(a2.path()), &root, &update_opts("2.1.0")).unwrap();
    assert_eq!(action_of(&report, WORKFLOW), Action::Merged);
    let merged = read(&root, WORKFLOW);
    let workflow: serde_yaml::Value = serde_yaml::from_str(&merged).unwrap();
    for job in ["gates", "candidate"] {
        assert_eq!(workflow["jobs"][job]["timeout-minutes"].as_u64(), Some(60));
    }
    assert!(merged.contains("GITLEAKS_VERSION=8.30.1"));
    assert!(!root.join(format!("{WORKFLOW}.new")).exists());
    let again = checked_update(&DirSource::new(a2.path()), &root, &update_opts("2.1.0")).unwrap();
    assert_eq!(action_of(&again, WORKFLOW), Action::KeptUserModified);
    assert_eq!(read(&root, WORKFLOW), merged);
}

fn kept_steps_are_warned_about(steps: &str, named: &str) {
    const SHIPPED: &str = include_str!("../../../assets/base/ci/codeflow-ci.yml");
    const CHECKOUT: &str = "    name: secret scan\n    runs-on: ubuntu-24.04\n    timeout-minutes: 30\n    steps:\n      \
                            - uses: actions/checkout@d23441a48e516b6c34aea4fa41551a30e30af803 # v6.1.0\n        with:\n          fetch-depth: 0\n          persist-credentials: false # no token left for repository code (TSK-1175)\n";
    isolate_git();
    let (_p, root) = project_dir();
    let (a1, _) = fixture_assets(false);
    let earlier = SHIPPED.replace("GITLEAKS_VERSION=8.30.1", "GITLEAKS_VERSION=8.30.0");
    assert_ne!(
        earlier, SHIPPED,
        "the earlier release differs in the scan step"
    );
    std::fs::write(a1.path().join("base/ci/codeflow-ci.yml"), &earlier).unwrap();
    scaffold::init(&DirSource::new(a1.path()), &root, &opts(None, "2.0.0")).unwrap();

    let workflow = ".github/workflows/codeflow-ci.yml";
    assert!(read(&root, workflow).contains(CHECKOUT));
    let mine = read(&root, workflow).replacen(CHECKOUT, &format!("{CHECKOUT}{steps}"), 1);
    std::fs::write(root.join(workflow), &mine).unwrap();

    let (a2, _) = fixture_assets(true);
    std::fs::write(a2.path().join("base/ci/codeflow-ci.yml"), SHIPPED).unwrap();
    let assets = DirSource::new(a2.path());
    let report = checked_update(&assets, &root, &update_opts("2.1.0")).unwrap();
    assert_eq!(action_of(&report, workflow), Action::Merged);
    let merged = read(&root, workflow);
    assert!(
        merged.contains("GITLEAKS_VERSION=8.30.1"),
        "upstream change applied"
    );
    assert!(merged.contains(steps), "the steps are kept");
    let warned = |report: &Report| {
        report.warnings.iter().any(|warning| {
            warning.starts_with(workflow)
                && warning.contains(&format!("runs {named} before its gitleaks step"))
                && warning.contains("move it after the gitleaks step or into another job")
        })
    };
    assert!(warned(&report), "{named}: {report}");

    // The warning stands on a later update with nothing to merge.
    let again = checked_update(&assets, &root, &update_opts("2.1.0")).unwrap();
    assert_eq!(action_of(&again, workflow), Action::KeptUserModified);
    assert!(warned(&again), "{named}: {again}");

    // Moved to a job of their own, they are no longer reported.
    let moved = merged.replace(steps, "");
    std::fs::write(
        root.join(workflow),
        format!("{moved}\n  setup:\n    runs-on: ubuntu-24.04\n    steps:\n{steps}"),
    )
    .unwrap();
    let after = checked_update(&assets, &root, &update_opts("2.1.0")).unwrap();
    assert!(
        after
            .warnings
            .iter()
            .all(|warning| !warning.contains("before its gitleaks step")),
        "{named}: {after}"
    );
}

/// A project that renamed the scan step, with a step of its own before it,
/// is told on every update that the step order needs a person's review:
/// update cannot recognise the scan, so it neither guesses nor stays silent.
#[test]
fn update_says_a_renamed_scan_step_needs_review() {
    const SHIPPED: &str = include_str!("../../../assets/base/ci/codeflow-ci.yml");
    const CHECKOUT: &str = "    name: secret scan\n    runs-on: ubuntu-24.04\n    timeout-minutes: 30\n    steps:\n      \
                            - uses: actions/checkout@d23441a48e516b6c34aea4fa41551a30e30af803 # v6.1.0\n        with:\n          fetch-depth: 0\n          persist-credentials: false # no token left for repository code (TSK-1175)\n";
    const SCAN: &str = "      - name: gitleaks\n";
    isolate_git();
    let (_p, root) = project_dir();
    let (a1, _) = fixture_assets(false);
    let earlier = SHIPPED.replace("GITLEAKS_VERSION=8.30.1", "GITLEAKS_VERSION=8.30.0");
    std::fs::write(a1.path().join("base/ci/codeflow-ci.yml"), &earlier).unwrap();
    scaffold::init(&DirSource::new(a1.path()), &root, &opts(None, "2.0.0")).unwrap();

    let workflow = ".github/workflows/codeflow-ci.yml";
    let current = read(&root, workflow);
    assert_eq!(current.matches(SCAN).count(), 1);
    let mine = current
        .replacen(
            CHECKOUT,
            &format!("{CHECKOUT}      - name: setup\n        run: ./scripts/setup.sh\n"),
            1,
        )
        .replacen(SCAN, "      - name: Repository credential scan\n", 1);
    std::fs::write(root.join(workflow), &mine).unwrap();

    let (a2, _) = fixture_assets(true);
    std::fs::write(a2.path().join("base/ci/codeflow-ci.yml"), SHIPPED).unwrap();
    let assets = DirSource::new(a2.path());
    let advised = |report: &Report| {
        report.warnings.iter().any(|warning| {
            warning.starts_with(workflow)
                && warning.contains("has no step named `gitleaks` with TRUSTED_SHA in its env")
                && warning.contains("review the job's step order by hand")
        })
    };
    let report = checked_update(&assets, &root, &update_opts("2.1.0")).unwrap();
    assert_eq!(action_of(&report, workflow), Action::Merged);
    let merged = read(&root, workflow);
    assert!(
        merged.contains("name: Repository credential scan")
            && merged.contains("./scripts/setup.sh")
    );
    assert!(advised(&report), "{report}");
    let again = checked_update(&assets, &root, &update_opts("2.1.0")).unwrap();
    assert!(advised(&again), "{again}");
}

/// TSK-241 AC-7: the shipped feedback template installs at the full tier
/// only, verbatim, and is a template `codeflow feedback new` can use.
#[test]
fn the_shipped_feedback_template_installs_at_the_full_tier_only() {
    let assets_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    let assets = DirSource::new(&assets_dir);
    let manifest = scaffold::ScaffoldManifest::load(&assets).unwrap();
    let entry = manifest
        .entries
        .iter()
        .find(|entry| entry.dest == "project-management/templates/feedback.md")
        .expect("the feedback template has a manifest entry");
    assert_eq!(entry.src, "pm/feedback.md.tmpl");
    assert_eq!(entry.tiers, vec![Tier::Full]);
    assert_eq!(entry.ownership, scaffold::Ownership::Managed);
    let shipped = include_str!("../../../assets/base/pm/feedback.md.tmpl");
    assert!(manifest.installs_verbatim(&assets, &entry.dest, shipped.as_bytes()));
    codeflow_core::feedback::check_template(shipped).unwrap();
}
