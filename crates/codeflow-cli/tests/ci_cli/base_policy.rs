//! The range is judged with the policy recorded at its base, as the hosted
//! job reads it from its base checkout (sathyassn/codeflow#22), and a base
//! git refuses to resolve is reported with git's own cause.
use super::{git, run_in};
use std::path::Path;
use std::process::Output;

const POLICY: &str = ".codeflow/policy.json";
/// The commit body rule at `block` with the shipped limits: as shipped it
/// only warns, and these tests need a verdict that fails.
const STRICT: &str = r#"{"git": {"commit_body": "block"}}"#;
const LOOSER: &str =
    r#"{"git": {"commit_body_max_bullets": 10, "commit_body_bullet_max_len": 100}}"#;
const FOUR_BULLETS: &str = "feat: add y\n\n- one\n- two\n- three\n- a fourth bullet\n";

fn write(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn commit(root: &Path, message: &str) {
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", message]);
}

/// `main` with `base_policy` (none when `None`) and a `feat/x` branch.
fn fixture(base_policy: Option<&str>) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "-b", "main"]);
    git(root, &["config", "user.email", "t@example.com"]);
    git(root, &["config", "user.name", "t"]);
    if let Some(policy) = base_policy {
        write(root, POLICY, policy);
    }
    write(root, "base.txt", "base\n");
    commit(root, "chore: init");
    git(root, &["switch", "-q", "-c", "feat/x"]);
    dir
}

fn ci(root: &Path) -> Output {
    run_in(
        root,
        &[
            "ci", "--base", "main", "--head", "HEAD", "--branch", "feat/x",
        ],
    )
}

fn said(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

#[test]
fn a_head_that_loosens_its_own_policy_gets_the_base_verdict() {
    let dir = fixture(Some(STRICT));
    let root = dir.path();
    write(root, POLICY, LOOSER);
    commit(root, "chore: loosen the commit body rules");
    write(root, "y.txt", "y\n");
    commit(root, FOUR_BULLETS);
    let out = ci(root);
    let said = said(&out);
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(said.contains("git.commit_body"), "{said}");
    assert!(
        said.contains("verifying against .codeflow/policy.json at base "),
        "{said}"
    );
    // A caller-chosen base is not presented as the hosted verdict.
    assert!(
        said.contains("the hosted verdict names the default branch's commit with --policy-from instead, so this is a local judgment"),
        "{said}"
    );
    assert!(
        said.contains("the working copy's .codeflow/policy.json differs from the one judging"),
        "{said}"
    );
}

/// sathyassn/codeflow#81: a change that lowers or removes a security level
/// is named for its reviewer; raising one or leaving it alone says nothing.
#[test]
fn a_head_that_lowers_a_security_level_is_named() {
    let dir = fixture(Some(
        r#"{"git": {"security_review": "block", "dep_audit": "warn"}}"#,
    ));
    let root = dir.path();
    write(root, POLICY, r#"{"git": {"security_review": "off"}}"#);
    commit(root, "chore: relax the security review");
    let out = ci(root);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("this change lowers git.security_review from block to off"),
        "{text}"
    );
    assert!(text.contains("this change removes git.dep_audit"), "{text}");
    for (key, was) in [("security_review", "block"), ("dep_audit", "warn")] {
        assert!(
            text.contains(&format!("clear it: restore git.{key} to {was} in {POLICY}")),
            "{text}"
        );
    }
    assert!(!String::from_utf8_lossy(&out.stderr).contains("this change"));

    let dir = fixture(Some(
        r#"{"git": {"security_review": "warn", "dep_audit": "warn"}}"#,
    ));
    let root = dir.path();
    write(
        root,
        POLICY,
        r#"{"git": {"security_review": "block", "dep_audit": "warn"}}"#,
    );
    commit(root, "chore: harden the security review");
    let text = said(&ci(root));
    assert!(!text.contains("this change lowers"), "{text}");
    assert!(!text.contains("this change removes"), "{text}");

    // Deleting the whole policy file removes both keys.
    let dir = fixture(Some(
        r#"{"git": {"security_review": "block", "dep_audit": "block"}}"#,
    ));
    let root = dir.path();
    std::fs::remove_file(root.join(POLICY)).unwrap();
    commit(root, "chore: drop the policy");
    let text = said(&ci(root));
    assert!(
        text.contains("this change removes git.security_review"),
        "{text}"
    );
    assert!(text.contains("this change removes git.dep_audit"), "{text}");
}

/// sathyassn/codeflow#81: a change that adds, edits or removes the project
/// setup hook is named, since the hook runs with the gate's authority.
#[test]
fn a_head_that_changes_the_setup_hook_is_named() {
    let dir = fixture(Some("{}"));
    let root = dir.path();
    let text = said(&ci(root));
    assert!(!text.contains("ci-setup.sh"), "{text}");
    write(root, ".codeflow/ci-setup.sh", "export X=1\n");
    commit(root, "ci: add the setup hook");
    let out = ci(root);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("this change adds .codeflow/ci-setup.sh"),
        "{text}"
    );
    assert!(
        text.contains("clear it: restore .codeflow/ci-setup.sh to its target state"),
        "{text}"
    );
    assert!(!String::from_utf8_lossy(&out.stderr).contains("this change adds"));
}

/// TSK-336 AC-11: a head that changes a managed workflow or the release
/// workflow gets a warning naming the triggers, permissions and jobs it
/// changes. It never blocks: the default branch's copy keeps judging.
#[test]
fn a_head_that_changes_a_workflow_is_warned_by_name() {
    const POLICY_WF: &str = ".github/workflows/codeflow-policy.yml";
    const RELEASE_WF: &str = ".github/workflows/codeflow-release.yml";
    let base_policy = "name: codeflow-policy\non:\n  pull_request_target:\npermissions:\n  contents: read\njobs:\n  commit-lint:\n    name: 'commit standards'\n    permissions:\n      contents: read\n    runs-on: ubuntu-24.04\n    steps:\n      - run: codeflow ci\n";
    let dir = fixture(Some("{}"));
    let root = dir.path();
    git(root, &["switch", "-q", "main"]);
    write(root, POLICY_WF, base_policy);
    write(root, RELEASE_WF, "on: pull_request\njobs:\n  release-impact:\n    name: release impact\n    runs-on: ubuntu-24.04\n    steps:\n      - run: true\n");
    commit(root, "ci: add the workflows");
    git(root, &["switch", "-q", "feat/x"]);
    git(root, &["merge", "-q", "--ff-only", "main"]);
    let quiet = said(&ci(root));
    assert!(!quiet.contains("ci.workflow_change"), "{quiet}");

    let widened = base_policy
        .replace("on:\n  pull_request_target:\n", "on:\n  pull_request_target:\n  push:\n")
        .replace("    permissions:\n      contents: read\n", "    permissions:\n      contents: write\n")
        + "  forged:\n    name: 'trusted: secret scan'\n    runs-on: ubuntu-24.04\n    steps:\n      - run: true\n";
    write(root, POLICY_WF, &widened);
    std::fs::remove_file(root.join(RELEASE_WF)).unwrap();
    commit(root, "ci: widen the policy workflow");
    let out = ci(root);
    let text = said(&out);
    assert!(text.contains("warning — ci.workflow_change"), "{text}");
    assert!(
        text.contains(&format!("this change edits {POLICY_WF}")),
        "{text}"
    );
    assert!(text.contains("adds triggers push"), "{text}");
    assert!(
        text.contains("adds jobs forged ('trusted: secret scan')"),
        "{text}"
    );
    assert!(
        text.contains("changes the permissions of jobs commit-lint ('commit standards')"),
        "{text}"
    );
    assert!(
        text.contains(&format!("this change edits {RELEASE_WF}")),
        "{text}"
    );
    assert!(
        text.contains("removes it: triggers pull_request; jobs release-impact ('release impact')"),
        "{text}"
    );
    assert!(
        text.contains("authority: the default branch's copy of each workflow"),
        "{text}"
    );
    assert_ne!(out.status.code(), Some(1), "a warning never blocks: {text}");
}

/// TSK-336 AC-11: the warning judges what the change does, base..head. The
/// pre-push hook widens the commit checks with `--commits-from` to the
/// default branch, whose range also holds the line's own workflow edits;
/// those are not this change's and are not warned about.
#[test]
fn the_workflow_warning_reads_the_change_not_the_widened_commit_range() {
    const POLICY_WF: &str = ".github/workflows/codeflow-policy.yml";
    let dir = fixture(Some("{}"));
    let root = dir.path();
    git(root, &["switch", "-q", "main"]);
    write(root, POLICY_WF, "on:\n  pull_request_target:\njobs:\n  commit-lint:\n    name: 'commit standards'\n    runs-on: ubuntu-24.04\n    steps:\n      - run: codeflow ci\n");
    commit(root, "ci: add the policy workflow");
    // The line changes the workflow; the task branch, cut from the line,
    // does not.
    git(root, &["switch", "-q", "-c", "line"]);
    write(root, POLICY_WF, "on:\n  pull_request_target:\n  push:\njobs:\n  commit-lint:\n    name: 'commit standards'\n    runs-on: ubuntu-24.04\n    steps:\n      - run: codeflow ci\n");
    commit(root, "ci: add a push trigger on the line");
    git(root, &["switch", "-q", "-C", "feat/x"]);
    write(root, "y.txt", "y\n");
    commit(root, "feat: add y");
    let out = run_in(
        root,
        &[
            "ci",
            "--base",
            "line",
            "--head",
            "HEAD",
            "--branch",
            "feat/x",
            "--commits-from",
            "main",
        ],
    );
    let text = said(&out);
    assert!(text.contains("the commit checks run over"), "{text}");
    assert!(!text.contains("ci.workflow_change"), "{text}");
}

#[test]
fn a_workflow_edit_in_invalid_utf8_bytes_is_still_warned() {
    // Both versions decode lossily to the same text, so only a comparison of
    // the raw bytes sees the edit.
    const POLICY_WF: &str = ".github/workflows/codeflow-policy.yml";
    let workflow = |byte: u8| {
        let mut bytes = b"on:\n  pull_request_target:\njobs:\n  commit-lint:\n    runs-on: ubuntu-24.04\n    steps:\n      - run: codeflow ci # ".to_vec();
        bytes.extend([byte, b'\n']);
        bytes
    };
    let dir = fixture(Some("{}"));
    let root = dir.path();
    git(root, &["switch", "-q", "main"]);
    std::fs::create_dir_all(root.join(".github/workflows")).unwrap();
    std::fs::write(root.join(POLICY_WF), workflow(0xff)).unwrap();
    commit(root, "ci: add the policy workflow");
    git(root, &["switch", "-q", "-C", "feat/x"]);
    std::fs::write(root.join(POLICY_WF), workflow(0xfe)).unwrap();
    commit(root, "ci: change one byte of the policy workflow");
    let text = said(&ci(root));
    assert!(
        text.contains(&format!("this change edits {POLICY_WF}")),
        "{text}"
    );
    assert!(text.contains("not valid UTF-8"), "{text}");
}

#[test]
fn the_base_policy_also_lets_through_what_it_allows() {
    let dir = fixture(Some(LOOSER));
    let root = dir.path();
    write(root, POLICY, STRICT);
    commit(root, "chore: tighten the commit body rules");
    write(root, "y.txt", "y\n");
    commit(root, FOUR_BULLETS);
    let out = ci(root);
    let said = said(&out);
    assert_eq!(out.status.code(), Some(0), "{said}");
    assert!(!said.contains("git.commit_body"), "{said}");
}

/// TSK-1077 AC-5: the adoption change itself, where the base proves the
/// policy file absent, is judged by the shipped defaults. Before, the
/// working copy the range wrote judged it, so a looser policy passed.
#[test]
fn a_base_without_a_policy_is_judged_by_the_shipped_defaults() {
    let dir = fixture(None);
    let root = dir.path();
    write(
        root,
        POLICY,
        r#"{"git": {"commit_format": "off", "commit_body_max_bullets": 10, "commit_body_bullet_max_len": 100, "conflict_markers": "off"}}"#,
    );
    commit(root, "chore: adopt codeflow");
    write(root, "y.txt", "y\n");
    commit(root, FOUR_BULLETS);
    write(root, "z.txt", "z\n");
    commit(root, "add z without a type");
    write(root, "w.txt", "<<<<<<< conflict\n");
    commit(root, "style: add w");
    let out = ci(root);
    let said = said(&out);
    // Shipped defaults block unresolved conflict markers even when HEAD turns
    // them off, and warn on unknown commit types, plain subjects, and body
    // limits.
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(said.contains("git.conflict_markers (block)"), "{said}");
    assert!(
        said.contains("w.txt:1 adds an unresolved opening conflict marker"),
        "{said}"
    );
    assert!(said.contains("git.commit_format (warn)"), "{said}");
    assert!(said.contains("commit type \"style\""), "{said}");
    assert!(said.contains("git.commit_body (warn)"), "{said}");
    assert!(
        said.contains(
            "codeflow ci: verifying against the shipped defaults, since .codeflow/policy.json is absent at base "
        ),
        "{said}"
    );
}

#[test]
fn an_invalid_base_policy_verifies_nothing() {
    let dir = fixture(Some(r#"{"git": {"commit_body": "sometimes"}}"#));
    let root = dir.path();
    write(root, POLICY, "{}");
    commit(root, "chore: repair the policy");
    let out = ci(root);
    let said = said(&out);
    assert_eq!(out.status.code(), Some(2), "{said}");
    assert!(said.contains("judged with the policy at "), "{said}");
}

/// Plant a replace ref on `main` for the history-overlay check. Git
/// refuses to write a ref to a missing object, so write it directly.
fn replace_the_base_with_a_missing_object(root: &Path) {
    let out = std::process::Command::new("git")
        .args(["rev-parse", "main"])
        .current_dir(root)
        .output()
        .unwrap();
    let sha = String::from_utf8(out.stdout).unwrap();
    write(
        root,
        &format!(".git/refs/replace/{}", sha.trim()),
        "0123456789012345678901234567890123456789\n",
    );
}

#[test]
fn a_base_git_refuses_is_reported_with_git_s_cause() {
    let dir = fixture(Some("{}"));
    let root = dir.path();
    write(root, "y.txt", "y\n");
    commit(root, "feat: add y");
    // Keep the ref valid and the history free of overlays, but truncate
    // main's loose commit object so Git itself refuses to resolve it.
    let sha = object_of(root, "main");
    remove_object(root, &sha);
    write(
        root,
        &format!(".git/objects/{}/{}", &sha[..2], &sha[2..]),
        "",
    );
    let out = ci(root);
    let said = said(&out);
    assert_ne!(out.status.code(), Some(0), "{said}");
    assert!(
        said.contains("cannot read revision main: error: object file ")
            && said.contains(" is empty"),
        "{said}"
    );
    assert!(!said.contains("fetch the base branch"), "{said}");
}

#[test]
fn a_replace_ref_on_the_base_is_reported_as_a_history_overlay() {
    let dir = fixture(Some("{}"));
    let root = dir.path();
    write(root, "y.txt", "y\n");
    commit(root, "feat: add y");
    replace_the_base_with_a_missing_object(root);
    let out = ci(root);
    let said = said(&out);
    assert_ne!(out.status.code(), Some(0), "{said}");
    assert!(
        said.contains("overlays its recorded history with the replace ref refs/replace/"),
        "{said}"
    );
    assert!(!said.contains("fetch the base branch"), "{said}");
}

/// `--policy-from` names the target tip apart from the range's base, so a
/// range that starts at an older fork point is judged by the target's
/// current policy, as the pre-push hook passes it.
#[test]
fn policy_from_judges_with_the_target_tip_not_the_fork_point() {
    let dir = fixture(Some(LOOSER));
    let root = dir.path();
    git(root, &["switch", "-q", "main"]);
    write(root, POLICY, STRICT);
    commit(root, "chore: tighten the commit body rules");
    git(root, &["switch", "-q", "feat/x"]);
    write(root, "y.txt", "y\n");
    commit(root, FOUR_BULLETS);
    let fork = run_in(
        root,
        &[
            "ci", "--base", "main~1", "--head", "HEAD", "--branch", "feat/x",
        ],
    );
    assert_eq!(fork.status.code(), Some(0), "{}", said(&fork));
    let out = run_in(
        root,
        &[
            "ci",
            "--base",
            "main~1",
            "--head",
            "HEAD",
            "--branch",
            "feat/x",
            "--policy-from",
            "main",
        ],
    );
    let said = said(&out);
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(said.contains("git.commit_body"), "{said}");
    assert!(said.contains("the commit --policy-from names"), "{said}");
}

/// `--commits-from` moves the commit checks off the base, so the banner
/// names both ranges and does not call the run the hosted verdict, which
/// checks commits from its base (review round five).
#[test]
fn commits_from_another_commit_is_never_called_the_hosted_verdict() {
    let dir = fixture(Some("{}"));
    let root = dir.path();
    write(root, "y.txt", "y\n");
    commit(root, FOUR_BULLETS);
    let out = run_in(
        root,
        &[
            "ci",
            "--base",
            "main",
            "--head",
            "HEAD",
            "--branch",
            "feat/x",
            "--commits-from",
            "HEAD",
        ],
    );
    let said = said(&out);
    assert!(said.contains("the commit checks run over"), "{said}");
    assert!(said.contains("the other checks over"), "{said}");
    assert!(said.contains("so this is not the hosted verdict"), "{said}");
    assert!(
        !said.contains("the hosted verdict names the default branch's commit"),
        "{said}"
    );
    // The same commit as the base keeps the one range and its wording.
    let same = run_in(
        root,
        &[
            "ci",
            "--base",
            "main",
            "--head",
            "HEAD",
            "--branch",
            "feat/x",
            "--commits-from",
            "main",
        ],
    );
    let same = self::said(&same);
    assert!(!same.contains("the commit checks run over"), "{same}");
    assert!(
        same.contains("the hosted verdict names the default branch's commit"),
        "{same}"
    );
}

/// The object id git resolves `spec` to in `root`.
fn object_of(root: &Path, spec: &str) -> String {
    let out = std::process::Command::new("git")
        .args(["rev-parse", spec])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(out.status.success(), "{spec}");
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

/// Delete the loose object `id`, as a damaged or partial clone lacks it.
fn remove_object(root: &Path, id: &str) {
    std::fs::remove_file(root.join(".git/objects").join(&id[..2]).join(&id[2..])).unwrap();
}

/// Issue 79, end to end: a head policy that cannot be read stops the run
/// before any check, never read as no policy and passed over.
#[test]
fn r24_a_head_policy_that_cannot_be_read_stops_the_run() {
    let dir = fixture(Some(
        r#"{"git": {"security_review": "block", "dep_audit": "warn"}}"#,
    ));
    let root = dir.path();
    write(
        root,
        POLICY,
        r#"{"git": {"security_review": "off", "dep_audit": "warn"}}"#,
    );
    commit(root, "chore: relax the security review");
    remove_object(root, &object_of(root, &format!("HEAD:{POLICY}")));
    let out = ci(root);
    let text = said(&out);
    assert_eq!(out.status.code(), Some(2), "{text}");
    assert!(text.contains("cannot read head configuration"), "{text}");
}

/// Issue 79, end to end: a head tree that cannot be read stops the run,
/// never read as the setup hook removed.
#[test]
fn r24_a_head_tree_that_cannot_be_read_stops_the_run() {
    let dir = fixture(None);
    let root = dir.path();
    git(root, &["switch", "-q", "main"]);
    write(root, ".codeflow/ci-setup.sh", "export X=1\n");
    commit(root, "ci: add the setup hook");
    git(root, &["switch", "-q", "feat/x"]);
    git(root, &["merge", "-q", "--ff-only", "main"]);
    write(root, ".codeflow/ci-setup.sh", "export X=2\n");
    commit(root, "ci: edit the setup hook");
    remove_object(root, &object_of(root, "HEAD:.codeflow"));
    let out = ci(root);
    let text = said(&out);
    assert_eq!(out.status.code(), Some(2), "{text}");
    assert!(text.contains("cannot read head configuration"), "{text}");
    assert!(
        !text.contains("this change removes .codeflow/ci-setup.sh"),
        "{text}"
    );
}
