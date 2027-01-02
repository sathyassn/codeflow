//! Real CLI test for `codeflow work settle --write` on a joined integration
//! line where B lands product work before A branches and changes only its own
//! record.

use std::path::Path;
use std::process::Command;

fn git(root: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(root)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Fixture")
        .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
        .env("GIT_COMMITTER_NAME", "Fixture")
        .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
        .env("GIT_AUTHOR_DATE", "2026-12-20T12:00:00Z")
        .env("GIT_COMMITTER_DATE", "2026-12-20T12:00:00Z")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn write(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn task_md(id: &str, status: &str, epic: &str, target: &str, closeout: &str) -> String {
    let n = id.trim_start_matches("TSK-").parse::<u64>().unwrap_or(0);
    format!(
        "---\nid: {id}\nuid: 00000000-0000-4000-8000-{n:012}\nepic_id: {epic}\nstandalone_reason: null\ntitle: \"Fixture {id}\"\nstatus: {status}\nwork_type: feat\nspecs: []\ndepends_on: []\nintegration_target: \"{target}\"\nexternal_refs: []\ncreated: 2026-12-20\n---\n\n# {id}: Fixture\n\n## Acceptance Criteria\n\n- AC-1 (must) behavior holds.\n\n## Closeout\n\n{closeout}\n"
    )
}

fn epic_md(id: &str) -> String {
    format!(
        "---\nid: {id}\nuid: 00000000-0000-4000-9000-000000000001\ntitle: \"Fixture {id}\"\nstatus: in_progress\nwork_type: feat\nspecs: []\ncreated: 2026-12-20\n---\n\n# {id}: Fixture\n\n## Acceptance Criteria\n\n- AC-1 (must) epic outcome.\n\n## Closeout\n\n"
    )
}

fn acceptance(reviewed: &str) -> String {
    format!(
        "```yaml\nacceptance:\n  reviewed: {reviewed}\n  review: session:fixture@sha256:00\n  criteria:\n    AC-1: verified | fixture check\n  journey: none | no journey criterion\n  not_verified: none\n  follow_ups: none: nothing left\n  verdict: approved\n```"
    )
}

fn seed_line_b_before_a(root: &Path, line: &str) {
    git(root, &["init", "-q", "-b", "main"]);
    write(root, "README.md", "fixture\n");
    write(root, ".codeflow/policy.json", "{}\n");
    write(
        root,
        "project-management/epics/EPC-001.md",
        &epic_md("EPC-001"),
    );
    write(
        root,
        "project-management/tasks/TSK-101.md",
        &task_md("TSK-101", "todo", "EPC-001", line, ""),
    );
    write(
        root,
        "project-management/tasks/TSK-102.md",
        &task_md("TSK-102", "todo", "EPC-001", line, ""),
    );
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "chore: start"]);
    git(root, &["branch", line]);

    // Task B lands product work on the line first.
    git(root, &["checkout", "-q", "-b", "task/TSK-102-b", line]);
    write(root, "src/b.rs", "pub fn b() {}\n");
    write(
        root,
        "project-management/tasks/TSK-102.md",
        &task_md("TSK-102", "complete", "EPC-001", line, ""),
    );
    git(root, &["add", "-A"]);
    git(
        root,
        &["commit", "-q", "-m", "feat(b): real product work (TSK-102)"],
    );
    git(root, &["checkout", "-q", line]);
    git(
        root,
        &[
            "merge",
            "--no-ff",
            "-q",
            "task/TSK-102-b",
            "-m",
            "Merge branch 'task/TSK-102-b' into integration/EPC-001-joined",
        ],
    );

    // Task A branches from the line AFTER B and changes only its own record.
    git(root, &["checkout", "-q", "-b", "task/TSK-101-a", line]);
    write(
        root,
        "project-management/tasks/TSK-101.md",
        &task_md("TSK-101", "todo", "EPC-001", line, "notes only"),
    );
    git(root, &["add", "-A"]);
    git(
        root,
        &["commit", "-q", "-m", "docs(records): notes for A (TSK-101)"],
    );
    let a_reviewed = git(root, &["rev-parse", "HEAD"]);
    write(
        root,
        "project-management/tasks/TSK-101.md",
        &task_md("TSK-101", "todo", "EPC-001", line, &acceptance(&a_reviewed)),
    );
    git(root, &["add", "-A"]);
    git(
        root,
        &[
            "commit",
            "-q",
            "-m",
            "docs(records): record acceptance for A",
        ],
    );
    git(root, &["checkout", "-q", line]);
    git(
        root,
        &[
            "merge",
            "--no-ff",
            "-q",
            "task/TSK-101-a",
            "-m",
            "Merge branch 'task/TSK-101-a' into integration/EPC-001-joined",
        ],
    );

    // Merge the integration line into main.
    git(root, &["checkout", "-q", "main"]);
    git(
        root,
        &[
            "merge",
            "--no-ff",
            "-q",
            line,
            "-m",
            "Merge pull request #21 from owner/integration/EPC-001-joined",
        ],
    );
}

#[test]
fn work_settle_write_on_line_b_before_a_leaves_records_only_a_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let line = "integration/EPC-001-joined";
    seed_line_b_before_a(root, line);

    let task_before =
        std::fs::read_to_string(root.join("project-management/tasks/TSK-101.md")).unwrap();
    let epic_before =
        std::fs::read_to_string(root.join("project-management/epics/EPC-001.md")).unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_codeflow"))
        .args(["work", "settle", "--write"])
        .current_dir(root)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "work settle --write failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("changes only records"),
        "expected records-only refusal in stdout:\n{stdout}"
    );
    assert!(
        stdout.contains("nothing to write"),
        "expected nothing to write in stdout:\n{stdout}"
    );
    assert!(
        !stdout.contains("wrote TSK-101: complete"),
        "records-only task A must not be closed:\n{stdout}"
    );

    let task_after =
        std::fs::read_to_string(root.join("project-management/tasks/TSK-101.md")).unwrap();
    let epic_after =
        std::fs::read_to_string(root.join("project-management/epics/EPC-001.md")).unwrap();
    assert_eq!(task_after, task_before, "TSK-101.md must stay unchanged");
    assert_eq!(epic_after, epic_before, "EPC-001.md must stay unchanged");
}
