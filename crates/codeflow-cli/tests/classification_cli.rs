//! Pull request classification in `codeflow ci` (TSK-104, SPC-013 R-64,
//! R-70 to R-72, R-78): CI fixtures per class, per unnamed surface, per
//! work prefix, the mismatched `Task:` line, the self-authorising record and
//! the spike path. Each test runs the Cargo-built binary in a tempdir
//! repository with durable work tracking on.

use std::path::Path;
use std::process::Command;

#[path = "support/process_folders.rs"]
mod process_folders;
use process_folders::isolated_home;

fn codeflow() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_codeflow"));
    cmd.env("CODEFLOW_HOME", isolated_home())
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env_remove("CODEFLOW_PR_BODY")
        .env_remove("GITHUB_EVENT_NAME")
        .env_remove("GITHUB_HEAD_REF")
        .env_remove("GITHUB_BASE_REF")
        .env_remove("CI_PIPELINE_SOURCE")
        .env_remove("CI_MERGE_REQUEST_IID")
        .env_remove("BITBUCKET_PR_ID")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE");
    cmd
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn task(id: &str, work_type: &str, status: &str) -> String {
    format!(
        "---\nid: {id}\nepic_id: EPC-001\nstandalone_reason: null\nintegration_target: main\ntitle: \"work {id}\"\nstatus: {status}\nwork_type: {work_type}\nspecs: []\ndepends_on: []\ncreated: 2026-09-26\n---\n\n# {id}: work\n\n## Description\n\nWork.\n\n## Acceptance Criteria\n\n- AC-1 When run, the system shall work.\n- AC-2 (journey) On a fresh project, the command shall succeed.\n"
    )
}

const EPIC: &str = "---\nid: EPC-001\ntitle: \"outcome\"\nstatus: planning\nwork_type: feat\nspecs: []\ncreated: 2026-09-26\n---\n\n# EPC-001: outcome\n\n## Summary\n\nAn outcome.\n\n## Acceptance Criteria\n\n- AC-1 When run, the system shall deliver.\n";

/// `main` holds an epic, a feature task TSK-001 and a spike TSK-002, and a
/// policy naming `src/**` as product code and `api/**` as watched.
fn tracked_repo(policy_git: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-b", "main"]);
    git(root, &["config", "user.email", "t@example.com"]);
    git(root, &["config", "user.name", "t"]);
    for sub in [
        "project-management/epics",
        "project-management/tasks",
        ".codeflow",
        "src",
    ] {
        std::fs::create_dir_all(root.join(sub)).unwrap();
    }
    std::fs::write(root.join("project-management/epics/EPC-001.md"), EPIC).unwrap();
    std::fs::write(
        root.join("project-management/tasks/TSK-001.md"),
        task("TSK-001", "feat", "todo"),
    )
    .unwrap();
    std::fs::write(
        root.join("project-management/tasks/TSK-002.md"),
        task("TSK-002", "spike", "todo"),
    )
    .unwrap();
    std::fs::write(
        root.join(".codeflow/policy.json"),
        format!("{{\n  \"schema_version\": 1,\n  \"git\": {{{policy_git}}}\n}}\n"),
    )
    .unwrap();
    std::fs::write(root.join("src/lib.rs"), "pub fn base() {}\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "chore: plan the work"]);
    dir
}

/// The planning order and one task for each pull request only warn as
/// shipped. This project refuses both, so a refusal shows in the exit code.
const DEFAULT_POLICY: &str =
    "\"product_paths\": [\"src/**\"], \"breaking_watch_paths\": [\"api/**\"], \
     \"work_planning\": \"block\", \"pr_one_task\": \"block\"";

/// The command a refusal by a rule of form names.
const LIGHTER_RULES: &str = "codeflow update --lighter-rules";

/// Commit `files` (path, content) on a new `branch` from `main`.
fn branch_with(root: &Path, branch: &str, files: &[(&str, &str)]) {
    git(root, &["switch", "-C", branch, "main"]);
    for (path, content) in files {
        let full = root.join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, content).unwrap();
    }
    git(root, &["add", "-A"]);
    git(root, &["commit", "-m", "chore: change for the fixture"]);
}

fn body(task_line: &str) -> String {
    format!(
        "## Summary\nA bounded change.\n\n- one change\n\n{task_line}\n\n## Changes\n- one change\n\n## Testing\n- focused test\n"
    )
}

fn ci(root: &Path, branch: &str, pr_body: &str) -> (i32, String) {
    ci_into(root, "main", branch, pr_body, None)
}

/// The commit a run judges for `branch`: the branch's own tip when the
/// fixture has that branch, else the checkout's HEAD (a branch context with
/// no local branch). Judging HEAD under another branch's name would test the
/// wrong range (TSK-1040, Codex round 07).
fn branch_head(root: &Path, branch: &str) -> String {
    let out = Command::new("git")
        .args([
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}^{{commit}}"),
        ])
        .current_dir(root)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .expect("git runs");
    if out.status.success() {
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    } else {
        "HEAD".to_string()
    }
}

/// The paths `branch` changes from `main`, as `git diff --name-status`
/// prints them.
fn range_changes(root: &Path, branch: &str) -> String {
    let out = Command::new("git")
        .args(["diff", "--name-status", &format!("main...{branch}")])
        .current_dir(root)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .expect("git runs");
    assert!(out.status.success(), "git diff main...{branch}");
    String::from_utf8(out.stdout).unwrap()
}

fn ci_into(
    root: &Path,
    base: &str,
    branch: &str,
    pr_body: &str,
    into: Option<&str>,
) -> (i32, String) {
    let head = branch_head(root, branch);
    let mut command = codeflow();
    command.arg("ci");
    if let Some(into) = into {
        command.args(["--into", into]);
    }
    let out = command
        .args([
            "--base",
            base,
            "--head",
            &head,
            "--branch",
            branch,
            "--pr-body",
            &with_reviews(root, &head, pr_body),
        ])
        .current_dir(root)
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    )
}

fn assert_passes(result: &(i32, String), what: &str) {
    assert_eq!(result.0, 0, "{what}: {}", result.1);
}

/// A request whose class cannot be worked out is judged as code and the
/// finding only warns (lean checks paper, line 70); whether the run passes
/// is up to the code checks it then gets.
fn assert_unclassified(result: &(i32, String), what: &str) {
    for needle in [
        "work.one_task (warn)",
        "is neither",
        "applying the code checks",
    ] {
        assert!(
            result.1.contains(needle),
            "{what}: missing {needle:?} in {}",
            result.1
        );
    }
    assert!(
        !result.1.contains("work.classification (block)"),
        "{what}: {}",
        result.1
    );
}

/// A missing, extra or mismatched `Task:` line only warns (lean checks
/// paper, line 70).
fn assert_task_line_warns(result: &(i32, String), what: &str, needle: &str) {
    for needle in [needle, "work.one_task (warn)"] {
        assert!(
            result.1.contains(needle),
            "{what}: missing {needle:?} in {}",
            result.1
        );
    }
    assert!(
        !result.1.contains("work.classification (block)"),
        "{what}: {}",
        result.1
    );
}

fn assert_blocks(result: &(i32, String), what: &str, needle: &str) {
    assert_eq!(result.0, 1, "{what}: {}", result.1);
    assert!(
        result.1.contains(needle),
        "{what}: missing {needle:?} in {}",
        result.1
    );
}

/// TSK-1040: a `Task:` value the body selects is the body's own text until a
/// record vouches for it, so no classification message or announcement
/// repeats it. Each case is refused as before, by its fixed category, and
/// the real binary prints the value on neither stream. The vouched task
/// (TSK-001 on its own record) is still announced by name.
#[test]
fn task_line_values_the_body_selects_never_reach_the_log() {
    let dir = tracked_repo(DEFAULT_POLICY);
    let root = dir.path();
    branch_with(root, "feat/work", &[("src/lib.rs", "pub fn w() {}\n")]);
    for (task_line, finding, canary) in [
        (
            "Task: CanaryUnitQ7x",
            "neither `TSK-NNN` nor `EPC-NNN`",
            "canaryunit",
        ),
        (
            "Task: TSK-001, CanaryListQ7x",
            "not a list of distinct epics",
            "canarylist",
        ),
        ("Task: TSK-987654", "has no task record", "987654"),
        ("Task: EPC-987654", "has no epic record", "987654"),
        ("Task: EPC-001, EPC-987654", "has no epic record", "987654"),
    ] {
        let result = ci(root, "feat/work", &body(task_line));
        assert_blocks(&result, task_line, finding);
        assert!(
            !result.1.to_lowercase().contains(canary),
            "{task_line}: {}",
            result.1
        );
    }
    branch_with(
        root,
        "fix/TSK-001-repair",
        &[("src/lib.rs", "pub fn r() {}\n")],
    );
    let result = ci(root, "fix/TSK-001-repair", &body("Task: TSK-987654"));
    assert_task_line_warns(&result, "mismatch", "names another task than branch");
    assert!(!result.1.contains("987654"), "{}", result.1);
    let result = ci(root, "feat/work", &body("Task: TSK-001"));
    assert_passes(&result, "a vouched task");
    assert!(result.1.contains("tracked TSK-001"), "{}", result.1);
}

/// Task line form warns and the branch's task supplies the work record.
#[test]
fn a_task_line_fault_warns_at_both_configured_levels() {
    const SHIPPED: &str = "\"product_paths\": [\"src/**\"]";
    let work = [("src/lib.rs", "pub fn r() {}\n")];
    let bodies = [
        ("Task: TSK-002", "names another task than branch"),
        (
            "Task: TSK-001\nTask: TSK-002",
            "the body has 2 `Task:` lines",
        ),
        ("Task: TSK-001, TSK-002", "not a list of distinct epics"),
        ("No line.", "no `Task:` line"),
    ];
    for level in ["", ", \"pr_one_task\": \"block\""] {
        let dir = tracked_repo(&format!("{SHIPPED}{level}"));
        let root = dir.path();
        branch_with(root, "fix/TSK-001-repair", &work);
        for (task_line, finding) in bodies {
            let (exit, out) = ci(root, "fix/TSK-001-repair", &body(task_line));
            assert_eq!(exit, 0, "{task_line}{level}: {out}");
            assert!(out.contains(finding), "{task_line}{level}: {out}");
            let note = out.contains("lifecycle invariant work.one_task (warn)")
                && out.contains("judge this pull request by the task its branch carries");
            assert!(note, "{task_line}{level}: {out}");
        }
        branch_with(root, "fix/repair", &work);
        let unnamed = ci(root, "fix/repair", &body("No line."));
        assert_blocks(
            &unnamed,
            "product work without a journey",
            "needs a task with a journey criterion",
        );
        assert!(unnamed.1.contains("work.one_task (warn)"), "{}", unnamed.1);
        assert!(!unnamed.1.contains(LIGHTER_RULES), "{}", unnamed.1);
    }
}

#[test]
fn a_second_record_warns_and_an_unbound_secret_scan_exemption_blocks() {
    let dir = tracked_repo("\"product_paths\": [\"src/**\"], \"pr_one_task\": \"block\"");
    let root = dir.path();
    let other = task("TSK-009", "fix", "todo");
    branch_with(
        root,
        "fix/TSK-001-repair",
        &[
            ("src/lib.rs", "pub fn r() {}\n"),
            ("project-management/tasks/TSK-009.md", &other),
        ],
    );
    let second = ci(root, "fix/TSK-001-repair", &body("Task: TSK-001"));
    // The second record only warns (lean checks paper, line 70). The one
    // block left is the id registry's: this fixture fetched no
    // `codeflow/registry` for the added record (R-20, unchanged since
    // 98fa46ed9).
    assert!(
        second.1.contains("work.one_task (warn)")
            && second.1.contains("only its own standalone task"),
        "{}",
        second.1
    );
    let blocks: Vec<&str> = second
        .1
        .lines()
        .filter(|line| line.contains("BLOCKED"))
        .collect();
    assert_eq!(
        blocks,
        vec!["codeflow ci: BLOCKED — lifecycle invariant work.id_registry (block)"],
        "{}",
        second.1
    );

    branch_with(root, "fix/exemption", &[(".gitleaksignore", "# notes\n")]);
    let two = body("Task: TSK-001\nTask: TSK-002");
    let exemption = ci(root, "fix/exemption", &two);
    assert_blocks(&exemption, "an exemption", "the body has 2 `Task:` lines");
    assert!(!exemption.1.contains(LIGHTER_RULES), "{}", exemption.1);
}

/// TSK-1040 (Codex round 05): a task-named change confined to
/// `.gitleaksignore` is a secret-scan exemption, and a deletion falls back to
/// tracked work. Neither route may repeat a `Task:` value the body selects
/// and no record vouches for, in an announcement, an admission error or a
/// remedy. A recorded task still passes as an exemption.
#[test]
fn exemption_routes_never_repeat_an_unrecorded_task() {
    let dir = tracked_repo(DEFAULT_POLICY);
    let root = dir.path();
    std::fs::write(root.join(".gitleaksignore"), "# notes\n").unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-m", "chore: add the scan ignore file"]);
    branch_with(
        root,
        "feat/exemption",
        &[(".gitleaksignore", "# notes changed\n")],
    );
    let modified = ci(root, "feat/exemption", &body("Task: TSK-987654"));
    assert_eq!(modified.0, 1, "modified: {}", modified.1);
    assert!(!modified.1.contains("987654"), "modified: {}", modified.1);
    let recorded = ci(root, "feat/exemption", &body("Task: TSK-001"));
    assert_eq!(recorded.0, 0, "a recorded exemption passes: {}", recorded.1);
    git(root, &["switch", "-C", "feat/exemption-removed", "main"]);
    git(root, &["rm", ".gitleaksignore"]);
    git(root, &["commit", "-m", "chore: drop the scan ignore file"]);
    let removed = ci(root, "feat/exemption-removed", &body("Task: TSK-987654"));
    assert_eq!(removed.0, 1, "removed: {}", removed.1);
    assert!(!removed.1.contains("987654"), "removed: {}", removed.1);
}

/// TSK-1040 (Codex round 06): a full-tier project tracks work durably before
/// its first task record exists, so a `Task:` value no record vouches for is
/// refused with the fixed diagnostic on the ordinary and the exemption
/// routes, and no announcement, admission error or remedy repeats it.
#[test]
fn a_full_tier_project_without_records_never_repeats_the_task_value() {
    let dir = tracked_repo(DEFAULT_POLICY);
    let root = dir.path();
    git(root, &["rm", "-rq", "project-management"]);
    std::fs::write(
        root.join(".codeflow/project.toml"),
        "schema_version = 1\ntier = \"full\"\nscaffold_version = \"3.0.0\"\nstack = \"rust\"\nareas = []\npolicy_armed = true\ngit_hooks = \"wired\"\npermission_preset = \"default\"\n",
    )
    .unwrap();
    std::fs::write(root.join(".gitleaksignore"), "# notes\n").unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "chore: full tier without records"]);
    branch_with(
        root,
        "feat/body-canary",
        &[("src/lib.rs", "pub fn changed() {}\n")],
    );
    branch_with(
        root,
        "feat/exemption",
        &[(".gitleaksignore", "# notes changed\n")],
    );
    git(root, &["switch", "-qC", "feat/exemption-removed", "main"]);
    git(root, &["rm", "-q", ".gitleaksignore"]);
    git(root, &["commit", "-qm", "chore: drop the scan ignore file"]);
    git(root, &["switch", "-q", "main"]);
    for (branch, change) in [
        ("feat/body-canary", "M\tsrc/lib.rs\n"),
        ("feat/exemption", "M\t.gitleaksignore\n"),
        ("feat/exemption-removed", "D\t.gitleaksignore\n"),
    ] {
        assert_eq!(range_changes(root, branch), change, "{branch}'s range");
        let result = ci(root, branch, &body("Task: TSK-987654"));
        assert!(
            result
                .1
                .contains(&format!("head {}", branch_head(root, branch))),
            "{branch} judged its own tip: {}",
            result.1
        );
        assert_blocks(&result, branch, "has no task record");
        assert!(!result.1.contains("987654"), "{branch}: {}", result.1);
    }
}

/// TSK-388: the pre-push hook hands `codeflow ci` the destination's default
/// branch as `--into`, and a remote can put control characters in that
/// name: an OSC title sequence, or the C1 control CSI that git accepts.
/// `codeflow ci` names the acceptance target escaped, and an ordinary name
/// unchanged.
#[test]
fn an_acceptance_target_holding_control_characters_is_named_escaped() {
    let dir = tracked_repo(DEFAULT_POLICY);
    let root = dir.path();
    branch_with(
        root,
        "feat/tracked",
        &[("src/lib.rs", "pub fn tracked() {}\n")],
    );
    for (into, shown) in [
        ("ev\u{1b}]0;owned\u{7}il", "ev\\x1b]0;owned\\x07il"),
        ("ev\u{9b}31mil", "ev\\x9b31mil"),
        ("release/next", "release/next"),
    ] {
        let (_, printed) = ci_into(
            root,
            "main",
            "feat/tracked",
            &body("Task: TSK-001"),
            Some(into),
        );
        assert!(
            printed.contains(&format!("acceptance target '{shown}' (--into)")),
            "{printed}"
        );
        assert!(
            !printed.contains(['\u{1b}', '\u{7}', '\u{9b}']),
            "{printed:?}"
        );
    }
}

/// TSK-388 round 1 (Grok F-1, F-2): `codeflow ci --branch` of a name that
/// holds a character git accepts and a terminal acts on (the C1 control
/// CSI, a line separator, a right-to-left override) names it escaped in
/// the branch context, the branch line and the branch-naming refusal.
#[test]
fn a_branch_context_holding_control_characters_is_named_escaped() {
    let dir = tracked_repo(DEFAULT_POLICY);
    let root = dir.path();
    branch_with(
        root,
        "feat/tracked",
        &[("src/lib.rs", "pub fn tracked() {}\n")],
    );
    for (branch, shown) in [
        ("ev\u{9b}31mil", "ev\\x9b31mil"),
        ("ev\u{2028}il", "ev\\u{2028}il"),
        ("ev\u{202e}lim", "ev\\u{202e}lim"),
    ] {
        let (_, printed) = ci_into(root, "main", branch, &body("Task: TSK-001"), None);
        for expected in [
            format!("branch context '{shown}' (--branch)"),
            format!("codeflow ci: branch '{shown}'"),
            format!("branch '{shown}' does not match"),
        ] {
            assert!(printed.contains(&expected), "{expected}: {printed}");
        }
        assert!(
            !printed.contains(['\u{9b}', '\u{2028}', '\u{202e}']),
            "{printed:?}"
        );
    }
}

/// AC-1: one fixture per class, and the unclassified and planning-only
/// negative controls.
#[test]
fn each_class_passes_and_an_unclassified_pull_request_blocks() {
    let dir = tracked_repo(DEFAULT_POLICY);
    let root = dir.path();

    branch_with(
        root,
        "feat/tracked",
        &[("src/lib.rs", "pub fn tracked() {}\n")],
    );
    let tracked = ci(root, "feat/tracked", &body("Task: TSK-001"));
    assert_passes(&tracked, "tracked");
    assert!(tracked
        .1
        .contains("class: tracked TSK-001 (from the Task: line)"));

    branch_with(root, "docs/typo", &[("docs/guide.md", "# Guide\n")]);
    let direct = ci(
        root,
        "docs/typo",
        &body("Task: none: fix a typo in the guide"),
    );
    assert_passes(&direct, "unnamed docs");
    assert!(direct.1.contains("is neither"), "{}", direct.1);

    branch_with(root, "plan/next", &[("docs/plan/next.md", "# Next\n")]);
    let planning = ci(root, "plan/next", &body("Task: EPC-001"));
    assert_passes(&planning, "planning-only");
    assert!(planning.1.contains("class: planning-only"));

    branch_with(
        root,
        "feat/unnamed",
        &[("src/lib.rs", "pub fn unnamed() {}\n")],
    );
    assert_blocks(
        &ci(root, "feat/unnamed", &body("")),
        "unclassified",
        "unclassified pull request",
    );

    branch_with(
        root,
        "plan/sneaky",
        &[("src/lib.rs", "pub fn sneaky() {}\n")],
    );
    assert_blocks(
        &ci(root, "plan/sneaky", &body("Task: EPC-001")),
        "planning PR with product code",
        "planning-only pull request touches a path outside the admitted set: src/lib.rs",
    );

    branch_with(root, "fix/bad", &[("docs/guide.md", "# Guide\n")]);
    assert_unclassified(
        &ci(root, "fix/bad", &body("Task: TSK-NNN | none: <reason>")),
        "template placeholder",
    );
}

/// Naming a task is required on every surface, regardless of legacy policy.
#[test]
fn an_unnamed_change_blocks_on_every_surface() {
    let dir = tracked_repo(DEFAULT_POLICY);
    let root = dir.path();
    let direct = body("Task: none: small change");
    for (path, _member) in [
        ("src/feature.rs", "product_paths"),
        ("api/schema.json", "watched_contract_paths"),
        (".codeflow/policy.json", "policy"),
        (".codeflow/git-hooks/pre-commit", "hook_sources"),
        ("Cargo.lock", "dependency_manifests"),
        ("web/package.json", "dependency_manifests"),
        ("project-management/templates/task.md", "record_schema"),
        ("AGENTS.md", "managed_instructions"),
        (".claude/skills/x/SKILL.md", "managed_instructions"),
        (".github/workflows/ci.yml", "ci_workflows"),
        ("docs/decisions/template.md", "shipped_templates"),
    ] {
        let content = if Path::new(path)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
        {
            "{\"schema_version\": 1}\n"
        } else {
            "x\n"
        };
        branch_with(root, "fix/direct", &[(path, content)]);
        assert_unclassified(&ci(root, "fix/direct", &direct), path);
    }

    let forbid = tracked_repo("\"direct_changes\": \"forbid\"");
    branch_with(
        forbid.path(),
        "docs/typo",
        &[("docs/guide.md", "# Guide\n")],
    );
    assert_unclassified(&ci(forbid.path(), "docs/typo", &direct), "forbidden");

    // An empty product list does not exempt unnamed work.
    let narrowed = tracked_repo("\"product_paths\": []");
    branch_with(
        narrowed.path(),
        "ci/tweak",
        &[(".github/workflows/ci.yml", "x\n")],
    );
    assert_unclassified(&ci(narrowed.path(), "ci/tweak", &direct), "narrowed");
}

/// AC-2: the anchored preflight runs for the named task whatever the branch
/// (a `fix/` pull request naming the release task), on every work prefix
/// carrying the id, and blocks a mismatched `Task:` line.
#[test]
fn the_preflight_runs_on_any_branch_and_a_mismatch_blocks() {
    let dir = tracked_repo(DEFAULT_POLICY);
    let root = dir.path();
    for branch in [
        "task/TSK-001-work",
        "fix/TSK-001-repair",
        "feat/TSK-001-thing",
    ] {
        branch_with(root, branch, &[("src/lib.rs", "pub fn work() {}\n")]);
        let result = ci(root, branch, &body("Task: TSK-001"));
        assert_passes(&result, branch);
        assert!(
            result
                .1
                .contains("class: tracked TSK-001 (from the Task: line)"),
            "{}",
            result.1
        );
    }

    branch_with(
        root,
        "fix/release-notes",
        &[("src/lib.rs", "pub fn notes() {}\n")],
    );
    assert_passes(
        &ci(root, "fix/release-notes", &body("Task: TSK-001")),
        "fix/ naming the task",
    );

    branch_with(
        root,
        "fix/TSK-001-repair",
        &[("src/lib.rs", "pub fn r() {}\n")],
    );
    assert_task_line_warns(
        &ci(root, "fix/TSK-001-repair", &body("Task: TSK-002")),
        "mismatch",
        "names another task than branch 'fix/TSK-001-repair' (TSK-001)",
    );

    // A task that is not startable fails the preflight through the Task line.
    let done = tracked_repo(DEFAULT_POLICY);
    std::fs::write(
        done.path().join("project-management/tasks/TSK-001.md"),
        task("TSK-001", "feat", "cancelled"),
    )
    .unwrap();
    git(done.path(), &["commit", "-am", "chore: cancel the task"]);
    branch_with(
        done.path(),
        "fix/late",
        &[("src/lib.rs", "pub fn late() {}\n")],
    );
    assert_blocks(
        &ci(done.path(), "fix/late", &body("Task: TSK-001")),
        "cancelled task without closeout",
        "work.valid_graph",
    );

    // A branch claiming an id with no visible record blocks too.
    branch_with(
        root,
        "fix/TSK-404-ghost",
        &[("src/lib.rs", "pub fn g() {}\n")],
    );
    assert_blocks(
        &ci(root, "fix/TSK-404-ghost", &body("Task: TSK-404")),
        "ghost id",
        "not present at the merge-base",
    );
}

/// AC-7: a pull request that adds a task record cannot claim that task.
#[test]
fn a_record_cannot_authorise_itself() {
    let dir = tracked_repo(DEFAULT_POLICY);
    let root = dir.path();
    branch_with(
        root,
        "feat/self",
        &[
            (
                "project-management/tasks/TSK-003.md",
                &task("TSK-003", "feat", "todo"),
            ),
            ("src/lib.rs", "pub fn self_made() {}\n"),
        ],
    );
    assert_blocks(
        &ci(root, "feat/self", &body("Task: TSK-003")),
        "self-authorising",
        "not present at the merge-base",
    );
}

/// AC-5: a spike lands findings and its own record; product code blocks.
#[test]
fn a_spike_lands_only_findings_and_its_record() {
    let dir = tracked_repo(DEFAULT_POLICY);
    let root = dir.path();
    let record = task("TSK-002", "spike", "todo").replace("Work.\n", "Work, with findings.\n");
    branch_with(
        root,
        "spike/TSK-002-probe",
        &[
            (
                "docs/research/cache-choice.md",
                "# Cache choice\n\nSources: none.\n",
            ),
            ("project-management/tasks/TSK-002.md", &record),
        ],
    );
    assert_passes(
        &ci(root, "spike/TSK-002-probe", &body("Task: TSK-002")),
        "spike findings",
    );

    branch_with(
        root,
        "spike/TSK-002-probe",
        &[
            ("docs/research/cache-choice.md", "# Cache choice\n"),
            ("src/cache.rs", "pub fn cache() {}\n"),
        ],
    );
    assert_blocks(
        &ci(root, "spike/TSK-002-probe", &body("Task: TSK-002")),
        "spike with code",
        "spike TSK-002 changes src/cache.rs",
    );

    // `Task: none` cannot drop the spike the branch carries.
    branch_with(root, "spike/TSK-002-probe", &[("README.md", "# Edited\n")]);
    assert_blocks(
        &ci(root, "spike/TSK-002-probe", &body("Task: none: small edit")),
        "spike with a direct line",
        "is neither",
    );
}

/// Merge `from` into the checked-out branch with a merge commit.
fn merge(root: &Path, from: &str) {
    git(
        root,
        &[
            "merge",
            "--no-ff",
            "-q",
            "-m",
            &format!("Merge {from}"),
            from,
        ],
    );
}

/// Complete the product task before its merge is judged as reviewed line work.
fn complete_line_task(root: &Path) {
    let reviewed = head(root);
    let path = root.join("project-management/tasks/TSK-003.md");
    let record = std::fs::read_to_string(&path).unwrap();
    let complete = format!("{}\n## Closeout\n\n```yaml\nacceptance:\n  reviewed: {reviewed}\n  review: https://example.test/review/1\n  criteria:\n    AC-1: verified | test ran\n    AC-2: verified | journey ran\n  journey: verified | CLI fixture\n  not_verified: none\n  follow_ups: none: fixture\n  verdict: approved\n```\n", record.replace("status: todo", "status: complete"));
    std::fs::write(path, complete).unwrap();
    git(
        root,
        &["commit", "-qam", "docs: complete the reviewed line task"],
    );
}

/// The line of EPC-001, checked out, holding one planned and landed task.
fn landed_epic_line(root: &Path) -> &'static str {
    let line = "integration/EPC-001-outcome";
    git(root, &["branch", line, "main"]);
    let record = task("TSK-003", "feat", "todo").replace(
        "integration_target: main",
        &format!("integration_target: {line}"),
    );
    branch_with(
        root,
        "plan/line",
        &[("project-management/tasks/TSK-003.md", &record)],
    );
    // Bind the hand-written record in the shared id registry (TSK-101), as
    // a maintainer's seed does, so the merge rule judges the line itself.
    let seeded = codeflow()
        .args(["ids", "seed"])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        seeded.status.success(),
        "ids seed: {}{}",
        String::from_utf8_lossy(&seeded.stdout),
        String::from_utf8_lossy(&seeded.stderr)
    );
    git(root, &["switch", "-q", line]);
    merge(root, "plan/line");
    git(root, &["switch", "-q", "-c", "task/TSK-003-work"]);
    std::fs::write(root.join("src/lib.rs"), "pub fn line() {}\n").unwrap();
    git(root, &["commit", "-qam", "feat: build on the line"]);
    complete_line_task(root);
    git(root, &["switch", "-q", line]);
    merge(root, "task/TSK-003-work");
    line
}

#[test]
fn a_verified_line_uses_its_epic_and_warns_about_a_mismatched_task_line() {
    let dir = tracked_repo(DEFAULT_POLICY);
    let root = dir.path();
    let line = landed_epic_line(root);
    for lines in [
        "Task: EPC-002\nTask: EPC-001",
        "Task: EPC-001\nTask: EPC-002",
    ] {
        let result = ci(root, line, &body(lines));
        assert_passes(&result, lines);
        assert!(
            result.1.contains("the body has 2 `Task:` lines"),
            "{}",
            result.1
        );
        assert!(
            result.1.contains("class: epic integration line of EPC-001"),
            "{}",
            result.1
        );
    }
}

/// An epic line holding one planned and landed task: the whole line lands
/// as one pull request, and only a verified line does.
#[test]
fn only_a_verified_epic_line_lands_as_one_pull_request() {
    let dir = tracked_repo(DEFAULT_POLICY);
    let root = dir.path();
    let line = landed_epic_line(root);

    let landed = ci(root, line, &body("Task: EPC-001"));
    assert_passes(&landed, "verified epic line");
    assert!(
        landed.1.contains("class: epic integration line of EPC-001"),
        "{}",
        landed.1
    );
    assert!(
        landed.1.contains("bound by provenance: TSK-003"),
        "{}",
        landed.1
    );

    // The same commits under a name that is not the epic's line.
    for (name, needle) in [
        ("integration/not-an-epic", "names no epic"),
        (
            "integration/EPC-009-other",
            "EPC-009, which has no epic record",
        ),
        (
            "integration/EPC-001-elsewhere",
            "no task of EPC-001 targets",
        ),
    ] {
        git(root, &["branch", "-f", name, line]);
        git(root, &["switch", "-q", name]);
        assert_blocks(&ci(root, name, &body("Task: EPC-001")), name, needle);
    }

    // An epic cancelled on the target after the line forked is closed.
    git(root, &["switch", "-q", "-c", "plan/cancel", "main"]);
    std::fs::write(
        root.join("project-management/epics/EPC-001.md"),
        EPIC.replace("status: planning", "status: cancelled"),
    )
    .unwrap();
    git(root, &["commit", "-qam", "chore: cancel the epic"]);
    git(root, &["switch", "-q", "main"]);
    merge(root, "plan/cancel");
    git(root, &["switch", "-q", line]);
    assert_blocks(
        &ci(root, line, &body("Task: EPC-001")),
        "cancelled after fork",
        "EPC-001 is cancelled",
    );
    git(root, &["switch", "-q", "main"]);
    git(root, &["reset", "-q", "--hard", "HEAD~1"]);
    git(root, &["switch", "-q", line]);

    // The line lands on the project's default target only.
    git(root, &["branch", "release/next", "main"]);
    git(root, &["switch", "-q", line]);
    assert_blocks(
        &ci_into(
            root,
            "release/next",
            line,
            &body("Task: EPC-001"),
            Some("release/next"),
        ),
        "wrong target",
        "lands on 'main', not 'release/next'",
    );

    // Work committed directly on the line is untracked.
    std::fs::write(root.join("src/lib.rs"), "pub fn untracked() {}\n").unwrap();
    git(root, &["commit", "-qam", "feat: slip one in"]);
    assert_blocks(
        &ci(root, line, &body("Task: EPC-001")),
        "untracked addition",
        "a commit made directly on the line",
    );
}

/// The range is one tree diff from the merge-base: a product change made
/// while resolving a merge counts, and paths are read without Git quoting.
#[test]
fn the_whole_range_is_classified_whatever_its_shape() {
    let dir = tracked_repo(DEFAULT_POLICY);
    let root = dir.path();
    branch_with(root, "side", &[("docs/plan/a.md", "# A\n")]);
    git(root, &["switch", "-q", "-C", "plan/merged", "main"]);
    git(root, &["merge", "--no-ff", "--no-commit", "side"]);
    std::fs::write(root.join("src/lib.rs"), "pub fn in_the_merge() {}\n").unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "Merge side"]);
    assert_blocks(
        &ci(root, "plan/merged", &body("Task: EPC-001")),
        "merge resolution",
        "planning-only pull request touches a path outside the admitted set: src/lib.rs",
    );
    assert_blocks(
        &ci(root, "plan/merged", &body("Task: none: merge")),
        "merge resolution, direct",
        "is neither",
    );

    // A product change in an earlier commit of the range still counts.
    branch_with(root, "fix/two", &[("src/lib.rs", "pub fn first() {}\n")]);
    std::fs::write(root.join("README.md"), "# Later\n").unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "docs: a later commit"]);
    assert_blocks(
        &ci(root, "fix/two", &body("Task: none: two commits")),
        "earlier commit",
        "is neither",
    );

    for (path, _member) in [
        ("src/\u{3c0}.rs", "product_paths"),
        (".claude/a\tb.md", "managed_instructions"),
    ] {
        // Windows file names cannot hold a tab; `π` still makes git quote
        // the path there.
        if cfg!(windows) && path.contains('\t') {
            continue;
        }
        branch_with(root, "fix/quoted", &[(path, "x\n")]);
        assert_blocks(
            &ci(root, "fix/quoted", &body("Task: none: quoted")),
            path,
            "is neither",
        );
    }
}

/// Tracking is read at the target: a pull request that deletes the records
/// or the full-tier state is still classified.
#[test]
fn a_pull_request_cannot_switch_tracking_off_for_itself() {
    let dir = tracked_repo(DEFAULT_POLICY);
    let root = dir.path();
    git(root, &["switch", "-q", "-c", "chore/untrack"]);
    git(root, &["rm", "-rq", "project-management"]);
    std::fs::write(root.join("src/lib.rs"), "pub fn after() {}\n").unwrap();
    git(root, &["commit", "-qam", "chore: drop the records"]);
    assert_blocks(
        &ci(root, "chore/untrack", &body("")),
        "records removed",
        "unclassified pull request",
    );

    let full = tracked_repo(DEFAULT_POLICY);
    let root = full.path();
    git(root, &["rm", "-rq", "project-management"]);
    std::fs::write(
        root.join(".codeflow/project.toml"),
        "schema_version = 1\ntier = \"full\"\nscaffold_version = \"3.0.0\"\nstack = \"rust\"\nareas = []\npolicy_armed = true\ngit_hooks = \"wired\"\npermission_preset = \"default\"\n",
    )
    .unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "chore: full tier without records"]);
    git(root, &["switch", "-q", "-c", "chore/downgrade"]);
    std::fs::write(
        root.join(".codeflow/project.toml"),
        std::fs::read_to_string(root.join(".codeflow/project.toml"))
            .unwrap()
            .replace("tier = \"full\"", "tier = \"standard\""),
    )
    .unwrap();
    std::fs::write(root.join("src/lib.rs"), "pub fn after() {}\n").unwrap();
    git(root, &["commit", "-qam", "chore: downgrade"]);
    assert_blocks(
        &ci(root, "chore/downgrade", &body("")),
        "tier downgraded",
        "unclassified pull request",
    );
    git(root, &["switch", "-q", "-c", "chore/unstate", "main"]);
    git(root, &["rm", "-q", ".codeflow/project.toml"]);
    std::fs::write(root.join("src/lib.rs"), "pub fn after() {}\n").unwrap();
    git(root, &["commit", "-qam", "chore: drop the state"]);
    assert_blocks(
        &ci(root, "chore/unstate", &body("")),
        "state removed",
        "unclassified pull request",
    );
}

#[test]
fn an_unclassified_request_warns_and_product_work_needs_a_journey() {
    let dir = tracked_repo(DEFAULT_POLICY);
    for path in ["docs/plan/next.md", "docs/guide.md", "src/new.rs"] {
        branch_with(dir.path(), "plan/next", &[(path, "change\n")]);
        for line in ["", "Task:", "Task: none: small work"] {
            let result = ci(dir.path(), "plan/next", &body(line));
            assert!(result.1.contains("class: code"), "{}", result.1);
            assert!(result.1.contains("work.one_task (warn)"), "{}", result.1);
            if path.starts_with("src/") {
                assert_blocks(&result, path, "needs a task with a journey criterion");
            } else {
                assert_passes(&result, path);
            }
        }
    }
}

#[test]
fn tracking_inactive_warns_about_missing_or_invalid_unit_names() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-b", "main"]);
    git(root, &["config", "user.email", "t@example.com"]);
    git(root, &["config", "user.name", "t"]);
    git(root, &["commit", "--allow-empty", "-m", "chore: start"]);
    // Without task records nothing is bound to the name, so as shipped a
    // missing one is a note.
    branch_with(root, "docs/shipped", &[("docs/guide.md", "guide\n")]);
    let shipped = ci(root, "docs/shipped", &body("Task: none"));
    assert_passes(&shipped, "a placeholder as shipped");
    assert!(shipped.1.contains("work.one_task (warn)"), "{}", shipped.1);

    git(root, &["switch", "main"]);
    std::fs::create_dir_all(root.join(".codeflow")).unwrap();
    std::fs::write(
        root.join(".codeflow/policy.json"),
        r#"{"schema_version":1,"git":{"pr_one_task":"block"}}"#,
    )
    .unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-m", "chore: refuse unnamed work"]);
    branch_with(root, "docs/unit", &[("docs/guide.md", "guide\n")]);
    assert_passes(
        &ci(root, "docs/unit", &body("Task: clarify installation")),
        "named unit",
    );
    for line in [
        "",
        "Task:",
        "Task: none",
        "Task: none: typo",
        "Task: `TSK-NNN | EPC-NNN | <unit name>`",
        "Task: TSK-NNN",
        "Task: one\nTask: two",
        "Task: `unclosed unit",
        "Task: unclosed unit`",
    ] {
        let result = ci(root, "docs/unit", &body(line));
        assert_passes(&result, line);
        assert!(
            result.1.contains("work.one_task (warn)"),
            "{line}: {}",
            result.1
        );
    }
}

#[test]
fn standalone_record_and_code_are_admitted_together_at_completion() {
    let dir = tracked_repo(DEFAULT_POLICY);
    let root = dir.path();
    let own = task("TSK-003", "feat", "todo")
        .replace("epic_id: EPC-001", "epic_id: null")
        .replace(
            "standalone_reason: null",
            "standalone_reason: one bounded outcome",
        );
    branch_with(
        root,
        "task/TSK-003-work",
        &[
            ("project-management/tasks/TSK-003.md", &own),
            ("src/new.rs", "pub fn work() {}\n"),
        ],
    );
    let seeded = codeflow()
        .args(["ids", "seed"])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        seeded.status.success(),
        "{}",
        String::from_utf8_lossy(&seeded.stderr)
    );
    let out = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(root)
        .output()
        .unwrap();
    let reviewed = String::from_utf8(out.stdout).unwrap().trim().to_string();
    let complete = format!("{}\n## Closeout\n\n```yaml\nacceptance:\n  reviewed: {reviewed}\n  review: https://example.test/review/1\n  criteria:\n    AC-1: verified | test ran\n    AC-2: verified | journey ran\n  journey: verified | CLI fixture\n  not_verified: none\n  follow_ups: none: done\n  verdict: approved\n```\n", own.replace("status: todo", "status: complete"));
    std::fs::write(root.join("project-management/tasks/TSK-003.md"), complete).unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "docs: complete standalone"]);
    assert_passes(
        &ci(root, "task/TSK-003-work", &body("Task: TSK-003")),
        "standalone completion",
    );
    let out = codeflow()
        .args(["work", "start", "TSK-003"])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("cannot start from status"));
    std::fs::write(
        root.join("project-management/tasks/TSK-004.md"),
        task("TSK-004", "feat", "todo"),
    )
    .unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "docs: add unrelated task"]);
    assert_blocks(
        &ci(root, "task/TSK-003-work", &body("Task: TSK-003")),
        "second record",
        "only its own standalone task record",
    );
}

const SPEC: &str = "---\nid: SPC-001\ntitle: \"contract\"\nstatus: draft\nopen_questions: []\n---\n\n# SPC-001: contract\n\n## Summary\n\nS.\n\n## Behavior\n\nB.\n\n## Open questions\n\nNone.\n";

/// A spec approval travels only in a planning-only change (R-32). A task
/// pull request that hides the approval behind a private merge on its own
/// branch is judged whole and refused, like the plain approval commit; only
/// a planning pull request landed on a verified epic line is judged by its
/// own change, so a later task merge on the line does not refuse the
/// line's pull request.
#[test]
fn a_spec_approval_behind_a_private_merge_is_refused() {
    let dir = tracked_repo(DEFAULT_POLICY);
    let root = dir.path();
    std::fs::create_dir_all(root.join("project-management/specs")).unwrap();
    std::fs::write(root.join("project-management/specs/SPC-001.md"), SPEC).unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "docs(specs): draft the contract"]);
    let approved = SPEC.replace("status: draft", "status: approved");
    for private in [false, true] {
        git(root, &["switch", "-q", "-C", "task/TSK-001-work", "main"]);
        if private {
            git(root, &["switch", "-q", "-C", "plan/private-approval"]);
        }
        std::fs::write(root.join("project-management/specs/SPC-001.md"), &approved).unwrap();
        git(
            root,
            &["commit", "-qam", "docs(specs): approve the contract"],
        );
        if private {
            git(root, &["switch", "-q", "task/TSK-001-work"]);
            merge(root, "plan/private-approval");
        }
        std::fs::write(root.join("src/new.rs"), "pub fn new() {}\n").unwrap();
        git(root, &["add", "-A"]);
        git(root, &["commit", "-qm", "feat: implement the work"]);
        assert_blocks(
            &ci(root, "task/TSK-001-work", &body("Task: TSK-001")),
            if private {
                "private merge"
            } else {
                "plain approval"
            },
            "a spec becomes approved only in a planning-only change",
        );
    }

    // The approval landed on a verified epic line by a planning PR.
    let line = line_with_planning_landing(root, &approved);
    assert_passes(
        &ci(root, line, &body("Task: EPC-001")),
        "planning landing on a verified line",
    );
}

/// A verified epic line: TSK-003 targets it, the spec approval lands by a
/// planning PR, then a task PR lands product code. Returns the line's name.
fn line_with_planning_landing(root: &Path, approved: &str) -> &'static str {
    let line = "integration/EPC-001-outcome";
    git(root, &["branch", line, "main"]);
    let record = task("TSK-003", "feat", "todo").replace(
        "integration_target: main",
        &format!("integration_target: {line}"),
    );
    branch_with(
        root,
        "plan/line",
        &[("project-management/tasks/TSK-003.md", &record)],
    );
    let seeded = codeflow()
        .args(["ids", "seed"])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(seeded.status.success(), "ids seed");
    git(root, &["switch", "-q", line]);
    merge(root, "plan/line");
    git(root, &["switch", "-q", "-c", "plan/approve"]);
    std::fs::write(root.join("project-management/specs/SPC-001.md"), approved).unwrap();
    git(
        root,
        &["commit", "-qam", "docs(specs): approve the contract"],
    );
    git(root, &["switch", "-q", line]);
    merge(root, "plan/approve");
    git(root, &["switch", "-q", "-c", "task/TSK-003-work"]);
    std::fs::write(root.join("src/lib.rs"), "pub fn line() {}\n").unwrap();
    git(root, &["commit", "-qam", "feat: build on the line"]);
    complete_line_task(root);
    git(root, &["switch", "-q", line]);
    merge(root, "task/TSK-003-work");
    line
}

/// `codeflow ci` as the shipped policy workflow calls it: a SHA base, the
/// pull request's target in the host's variables, no `--into`; `extra`
/// adds arguments and `env` the host variables.
fn ci_hosted(
    root: &Path,
    base: &str,
    branch: &str,
    pr_body: &str,
    extra: &[&str],
    env: &[(&str, &str)],
) -> (i32, String) {
    let mut cmd = codeflow();
    cmd.args([
        "ci",
        "--base",
        base,
        "--head",
        "HEAD",
        "--branch",
        branch,
        "--pr-body",
        pr_body,
    ])
    .args(extra);
    for (key, value) in env {
        cmd.env(key, value);
    }
    let out = cmd.current_dir(root).output().unwrap();
    (
        out.status.code().unwrap_or(-1),
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    )
}

/// The shipped policy workflow passes the base as a SHA and names the pull
/// request's target only in the host's variables (A184-R3-1). The line
/// proof reads that target, `--into`, or the default work target, never
/// the SHA, so a verified line is recognized by classification, acceptance
/// and the record judge; a target the line does not land on still refuses.
#[test]
fn a_verified_line_is_recognized_from_a_sha_base() {
    let dir = tracked_repo(DEFAULT_POLICY);
    let root = dir.path();
    std::fs::create_dir_all(root.join("project-management/specs")).unwrap();
    std::fs::write(root.join("project-management/specs/SPC-001.md"), SPEC).unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "docs(specs): draft the contract"]);
    let approved = SPEC.replace("status: draft", "status: approved");
    let line = line_with_planning_landing(root, &approved);
    let sha = String::from_utf8(
        Command::new("git")
            .args(["rev-parse", "main"])
            .current_dir(root)
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap()
    .trim()
    .to_string();
    let epic = body("Task: EPC-001");
    for (what, extra, env) in [
        (
            "GitHub pull request target",
            &[][..],
            &[
                ("GITHUB_EVENT_NAME", "pull_request"),
                ("GITHUB_BASE_REF", "main"),
            ][..],
        ),
        ("--into", &["--into", "main"][..], &[][..]),
        ("default work target", &[][..], &[][..]),
    ] {
        let result = ci_hosted(root, &sha, line, &epic, extra, env);
        assert_passes(&result, what);
        assert!(
            result.1.contains("class: epic integration line of EPC-001"),
            "{what}: {}",
            result.1
        );
    }
    git(root, &["branch", "release/next", "main"]);
    assert_blocks(
        &ci_hosted(root, &sha, line, &epic, &["--into", "release/next"], &[]),
        "a target the line does not land on",
        "lands on 'main', not 'release/next'",
    );
}

fn run(root: &Path, args: &[&str]) -> (i32, String) {
    let out = codeflow().args(args).current_dir(root).output().unwrap();
    (
        out.status.code().unwrap_or(-1),
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    )
}

fn head(root: &Path) -> String {
    let out = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(root)
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

/// An epic acceptance block, reviewed at `reviewed`, with AC-1's result.
fn epic_block(reviewed: &str, ac1: &str) -> String {
    format!("acceptance:\n  reviewed: {reviewed}\n  review: https://example.test/review/1\n  criteria:\n    AC-1: {ac1}\n  journey: none | no journey criterion\n  not_verified: none\n  follow_ups: none: done\n  verdict: approved\n")
}

/// TSK-214 (sathyassn/codeflow#25): an epic criterion served only by a
/// cancelled task closes on the epic's own block, whose review and waiver
/// bind as a task's do, through the verb, a hand edit judged by CI and a
/// planning pull request. A live serving task is never replaced by it.
#[test]
#[allow(clippy::too_many_lines)] // One fixture walks the verb, the hand edit and CI in order.
fn a_cancelled_only_epic_criterion_closes_only_on_a_bound_own_block() {
    let dir = tracked_repo(DEFAULT_POLICY);
    let root = dir.path();
    let scratch = tempfile::tempdir().unwrap();
    let file = scratch.path().join("acceptance.yaml");
    let epic_path = "project-management/epics/EPC-001.md";
    let serving = task("TSK-001", "feat", "todo").replace(
        "- AC-1 When run, the system shall work.",
        "- AC-1 When run, the system shall work (serves EPC-001 AC-1)",
    );
    branch_with(
        root,
        "plan/close",
        &[("project-management/tasks/TSK-001.md", &serving)],
    );

    // Negative control: a live serving task is not replaced by the block.
    std::fs::write(&file, epic_block(&head(root), "verified | the release PR")).unwrap();
    let (code, out) = run(
        root,
        &[
            "epic",
            "status",
            "EPC-001",
            "complete",
            "--acceptance",
            file.to_str().unwrap(),
        ],
    );
    assert_ne!(code, 0, "{out}");
    assert!(
        out.contains("no complete serving task verified it"),
        "{out}"
    );

    // Cancel both tasks, then amend AC-1 in a planning change.
    for id in ["TSK-001", "TSK-002"] {
        let (code, out) = run(
            root,
            &[
                "task",
                "status",
                id,
                "cancelled",
                "--reason",
                "replaced",
                "--scope",
                "the epic's own evidence",
            ],
        );
        assert_eq!(code, 0, "{out}");
    }
    git(root, &["add", "-A"]);
    git(root, &["commit", "-m", "docs(tasks): cancel the tasks"]);
    let epic = std::fs::read_to_string(root.join(epic_path)).unwrap();
    std::fs::write(
        root.join(epic_path),
        epic.replace("shall deliver.", "shall deliver, or is waived."),
    )
    .unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-m", "docs(epics): amend AC-1"]);
    let amendment = head(root);
    let reviewed = head(root);

    // The verb refuses a waiver that names no commit.
    std::fs::write(&file, epic_block(&reviewed, "waived | deadbee")).unwrap();
    let (code, out) = run(
        root,
        &[
            "epic",
            "status",
            "EPC-001",
            "complete",
            "--acceptance",
            file.to_str().unwrap(),
        ],
    );
    assert_ne!(code, 0, "{out}");
    assert!(
        out.contains("AC-1 waiver names deadbee, which is not a commit here"),
        "{out}"
    );

    // The same block written by hand: CI refuses it.
    let epic = std::fs::read_to_string(root.join(epic_path)).unwrap();
    let by_hand = format!(
        "{}\n## Closeout\n\n```yaml\n{}```\n",
        epic.replace("status: planning", "status: complete"),
        epic_block(&reviewed, "waived | deadbee")
    );
    std::fs::write(root.join(epic_path), &by_hand).unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-m", "docs(epics): close by hand"]);
    assert_blocks(
        &ci(root, "plan/close", &body("Task: EPC-001")),
        "hand-written fabricated waiver",
        "AC-1 waiver names deadbee",
    );
    git(root, &["reset", "-q", "--hard", "HEAD~1"]);

    // A real planning amendment the review saw: the verb closes, CI passes.
    std::fs::write(
        &file,
        epic_block(&reviewed, &format!("waived | {amendment}")),
    )
    .unwrap();
    let (code, out) = run(
        root,
        &[
            "epic",
            "status",
            "EPC-001",
            "complete",
            "--acceptance",
            file.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 0, "{out}");
    git(root, &["add", "-A"]);
    git(root, &["commit", "-m", "docs(epics): close the epic"]);
    assert_passes(
        &ci(root, "plan/close", &body("Task: EPC-001")),
        "bound own block",
    );
}

/// An epic block deferring AC-1 with `result`, listing `follow_ups`.
fn deferred_epic_block(reviewed: &str, result: &str, follow_ups: &str) -> String {
    epic_block(reviewed, result).replace(
        "follow_ups: none: done",
        &format!("follow_ups: {follow_ups}"),
    )
}

/// sathyassn/codeflow#106 (SPC-013 R-33, R-62): an `(after release)` epic
/// criterion served by an open follow-up task closes on the epic block's
/// `deferred` line that names that task, through the verb and CI. The same
/// block still refuses a criterion that is not after-release, a line that
/// names a task which does not serve it, and any line once every serving task
/// is cancelled.
#[test]
#[allow(clippy::too_many_lines)] // One fixture walks the controls, the verb and CI in order.
fn an_after_release_epic_criterion_closes_as_deferred_to_its_open_follow_up() {
    let dir = tracked_repo(DEFAULT_POLICY);
    let root = dir.path();
    let scratch = tempfile::tempdir().unwrap();
    let file = scratch.path().join("acceptance.yaml");
    let epic_path = "project-management/epics/EPC-001.md";
    let after_release = EPIC.replace(
        "- AC-1 When run, the system shall deliver.",
        "- AC-1 When run, the system shall deliver (after release)",
    );
    let follow_up = task("TSK-003", "feat", "todo")
        .replace(
            "epic_id: EPC-001\nstandalone_reason: null",
            "epic_id: null\nstandalone_reason: \"runs after the epic lands\"",
        )
        .replace(
            "- AC-1 When run, the system shall work.",
            "- AC-1 When run, the system shall work (serves EPC-001 AC-1)",
        );
    // Planned on `main`, so the pull request adds no record.
    std::fs::write(root.join(epic_path), &after_release).unwrap();
    std::fs::write(root.join("project-management/tasks/TSK-003.md"), &follow_up).unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-m", "docs(records): plan the follow-up"]);
    git(root, &["switch", "-C", "plan/close", "main"]);
    for id in ["TSK-001", "TSK-002"] {
        let (code, out) = run(
            root,
            &[
                "task",
                "status",
                id,
                "cancelled",
                "--reason",
                "replaced",
                "--scope",
                "the follow-up",
            ],
        );
        assert_eq!(code, 0, "{out}");
    }
    git(root, &["add", "-A"]);
    git(
        root,
        &["commit", "-m", "docs(tasks): cancel the other tasks"],
    );
    let reviewed = head(root);
    let close = |block: String| {
        std::fs::write(&file, block).unwrap();
        run(
            root,
            &[
                "epic",
                "status",
                "EPC-001",
                "complete",
                "--acceptance",
                file.to_str().unwrap(),
            ],
        )
    };
    let deferred = "deferred | owner: coordinator; window: the first nightly run after release; follow-up: TSK-003";

    // Control: a line naming a task that does not serve the criterion.
    let (code, out) = close(deferred_epic_block(
        &reviewed,
        &deferred.replace("TSK-003", "TSK-001"),
        "TSK-001",
    ));
    assert_ne!(code, 0, "{out}");
    assert!(
        out.contains("does not defer it to an open serving task"),
        "{out}"
    );

    // Control: the same block for a criterion that is not after-release.
    std::fs::write(root.join(epic_path), EPIC).unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-m", "docs(epics): drop the tag"]);
    let (code, out) = close(deferred_epic_block(&head(root), deferred, "TSK-003"));
    assert_ne!(code, 0, "{out}");
    assert!(
        out.contains("no complete serving task verified it"),
        "{out}"
    );
    git(root, &["reset", "-q", "--hard", "HEAD~1"]);

    // Control: every serving task cancelled, so no open server exists, and
    // the line names the cancelled task or an id that is no record.
    let (code, out) = run(
        root,
        &[
            "task",
            "status",
            "TSK-003",
            "cancelled",
            "--reason",
            "replaced",
            "--scope",
            "dropped",
        ],
    );
    assert_eq!(code, 0, "{out}");
    git(root, &["add", "-A"]);
    git(root, &["commit", "-m", "docs(tasks): cancel the follow-up"]);
    for name in ["TSK-003", "TSK-009"] {
        let (code, out) = close(deferred_epic_block(
            &head(root),
            &deferred.replace("TSK-003", name),
            name,
        ));
        assert_ne!(code, 0, "{name}: {out}");
        assert!(
            out.contains("does not defer it to an open serving task"),
            "{name}: {out}"
        );
    }
    git(root, &["reset", "-q", "--hard", "HEAD~1"]);

    // The issue's reproduction: the documented block closes the epic.
    let (code, out) = close(deferred_epic_block(&reviewed, deferred, "TSK-003"));
    assert_eq!(code, 0, "{out}");
    git(root, &["add", "-A"]);
    git(root, &["commit", "-m", "docs(epics): close the epic"]);
    assert_passes(
        &ci(root, "plan/close", &body("Task: EPC-001")),
        "deferred after-release criterion",
    );
}

/// One approving Reviews row for the whole unit at each commit an acceptance
/// block at `rev` binds (issue 121), or `fallback` when none is bound.
fn review_rows(root: &Path, rev: &str, fallback: &str) -> String {
    let out = std::process::Command::new("git")
        .args([
            "grep",
            "-h",
            "-o",
            "-E",
            "reviewed: [0-9a-f]{40}",
            rev,
            "--",
            "project-management",
        ])
        .current_dir(root)
        .output()
        .unwrap();
    let rows: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| line.split_whitespace().last())
        .map(|sha| format!("| Reviewer | whole unit at {sha} | approved |"))
        .collect();
    if rows.is_empty() {
        fallback.to_string()
    } else {
        rows.join("\n")
    }
}

/// `body` with a Reviews section approving each bound commit at `rev`,
/// unless it already has one or nothing is bound.
fn with_reviews(root: &Path, rev: &str, body: &str) -> String {
    let rows = review_rows(root, rev, "");
    if rows.is_empty() || body.contains("## Reviews") {
        body.to_string()
    } else {
        format!("{body}\n\n## Reviews\n\n| Reviewer | Scope | Verdict |\n|---|---|---|\n{rows}\n")
    }
}

/// `codeflow ci` as a pull request check whose draft state is `draft`.
fn ci_draft(root: &Path, branch: &str, pr_body: &str, draft: &str) -> (i32, String) {
    let head = branch_head(root, branch);
    let out = codeflow()
        .env("CODEFLOW_PR_DRAFT", draft)
        .env_remove("GITHUB_EVENT_PATH")
        .args([
            "ci",
            "--base",
            "main",
            "--head",
            &head,
            "--branch",
            branch,
            "--pr-body",
            &with_reviews(root, &head, pr_body),
        ])
        .current_dir(root)
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    )
}

/// TSK-451 AC-8: once ready, a code pull request's Testing section cites
/// `codeflow test --mode quick` for the head tree, reported at the Testing
/// check's level (warn); a draft owes none, and nor does a project without
/// `codeflow test`.
#[test]
fn a_ready_code_pull_request_cites_the_quick_run_and_a_draft_owes_none() {
    const MISSING: &str = "PR Testing cites no `codeflow test --mode quick` run for the head tree";
    let dir = tracked_repo(DEFAULT_POLICY);
    let root = dir.path();
    branch_with(
        root,
        "feat/tracked",
        &[("src/lib.rs", "pub fn tracked() {}\n")],
    );
    let plain = body("Task: TSK-001");
    let unconfigured = ci_draft(root, "feat/tracked", &plain, "false");
    assert_passes(&unconfigured, "no codeflow test configured");
    assert!(!unconfigured.1.contains(MISSING), "{}", unconfigured.1);

    branch_with(
        root,
        "feat/tracked",
        &[
            ("src/lib.rs", "pub fn tracked() {}\n"),
            (".codeflow/test-config.json", "{}\n"),
        ],
    );
    let ready = ci_draft(root, "feat/tracked", &plain, "false");
    assert_passes(&ready, "a ready PR without the citation warns");
    assert!(ready.1.contains(MISSING), "{}", ready.1);
    assert!(ready.1.contains("warning"), "{}", ready.1);

    let draft = ci_draft(root, "feat/tracked", &plain, "true");
    assert_passes(&draft, "a draft");
    assert!(!draft.1.contains(MISSING), "{}", draft.1);

    let cited = plain.replace(
        "- focused test\n",
        "- focused test\n- At HEAD, `codeflow test --mode quick`: 12 passed\n",
    );
    let ready_cited = ci_draft(root, "feat/tracked", &cited, "false");
    assert_passes(&ready_cited, "a ready PR with the citation");
    assert!(!ready_cited.1.contains(MISSING), "{}", ready_cited.1);
}

/// TSK-451 AC-4: one `codeflow ci` run validates the docs once, as
/// `work.valid_graph`.
#[test]
fn one_run_validates_the_docs_once() {
    let dir = tracked_repo(DEFAULT_POLICY);
    let root = dir.path();
    branch_with(
        root,
        "task/TSK-001-work",
        &[("src/lib.rs", "pub fn work() {}\n")],
    );
    let run = ci(root, "task/TSK-001-work", &body("Task: TSK-001"));
    assert_passes(&run, "a tracked task pull request");
    assert_eq!(
        run.1.matches("codeflow ci: work.valid_graph:").count(),
        1,
        "{}",
        run.1
    );
}
