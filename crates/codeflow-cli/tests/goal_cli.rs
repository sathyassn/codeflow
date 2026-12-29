//! `codeflow goal show` and `codeflow goal check` through the CLI Cargo
//! built, on temporary repositories. No network; the `codeflow` on the
//! user's `PATH` is never used.

use std::path::Path;
use std::process::{Command, Output};

#[path = "support/process_folders.rs"]
mod process_folders;
use process_folders::isolated_home;

fn with_env(command: &mut Command) -> &mut Command {
    command
        .env("CODEFLOW_HOME", isolated_home())
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Journey")
        .env("GIT_AUTHOR_EMAIL", "journey@example.test")
        .env("GIT_COMMITTER_NAME", "Journey")
        .env("GIT_COMMITTER_EMAIL", "journey@example.test")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
}

fn codeflow(root: &Path, args: &[&str]) -> Output {
    with_env(&mut Command::new(env!("CARGO_BIN_EXE_codeflow")))
        .args(args)
        .current_dir(root)
        .output()
        .expect("codeflow runs")
}

fn git(root: &Path, args: &[&str]) -> String {
    let out = with_env(&mut Command::new("git"))
        .args(args)
        .current_dir(root)
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).to_string()
}

fn write(root: &Path, path: &str, text: &str) {
    let file = root.join(path);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, text).unwrap();
}

const TASK: &str = "---\nid: TSK-001\ntitle: \"Build the board\"\nstatus: STATUS\nepic_id: null\nstandalone_reason: \"fixture\"\nwork_type: feat\ncreated: 2026-12-01\n---\n\n# TSK-001\n";

const GOAL: &str = r#"---
statement: "The board shows the real state of work."
finished_when:
  - id: board-done
    text: "The board task is merged."
    proven_by: ["merge:TSK-001"]
deliveries:
  - id: board
    outcome: "The board export is on main."
    priority: critical
    due:
      first: "2026-12-28"
    scope: [TSK-001]
  - id: later
    outcome: "Version 2.0.0 is published."
    priority: critical
    due:
      first: "2026-12-28"
    proven_by: ["release:v2.0.0"]
---
"#;

/// A repository whose `main` holds the task record (with `status`) and,
/// through a merge commit named like a host's, the goal record.
fn repository(status: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "-b", "main"]);
    write(
        root,
        "project-management/tasks/TSK-001.md",
        &TASK.replace("STATUS", status),
    );
    write(root, "README.md", "fixture\n");
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "chore: start"]);
    git(root, &["checkout", "-q", "-b", "plan/goal-record"]);
    write(root, "project-management/goal.md", GOAL);
    git(root, &["add", "-A"]);
    git(
        root,
        &["commit", "-q", "-m", "docs(goal): propose the goal"],
    );
    git(root, &["checkout", "-q", "main"]);
    git(
        root,
        &[
            "merge",
            "-q",
            "--no-ff",
            "-m",
            "Merge pull request #7 from owner/plan/goal-record",
            "plan/goal-record",
        ],
    );
    dir
}

fn show_json(root: &Path) -> serde_json::Value {
    let out = codeflow(root, &["goal", "show", "--json"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("goal show --json prints JSON")
}

fn show_text(root: &Path) -> String {
    let out = codeflow(root, &["goal", "show"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).expect("goal show prints text")
}

#[test]
fn a_merge_on_main_is_no_approval_and_the_reason_says_since_when() {
    let dir = repository("todo");
    let goal = show_json(dir.path());
    let approval = &goal["value"]["approval"];
    assert!(approval["value"].is_null(), "{approval}");
    assert_eq!(approval["missing"]["key"], "no_approval");
    let detail = approval["missing"]["detail"].as_str().unwrap();
    let merge = git(dir.path(), &["rev-parse", "main"]);
    assert!(detail.contains(" since "), "{detail}");
    assert!(detail.contains(&merge), "{detail}");
    assert!(detail.contains("pull request #7"), "{detail}");
    // The merge commit's author is "Journey" here and must not appear.
    assert!(!goal.to_string().contains("Journey"), "{goal}");
    let text = show_text(dir.path());
    assert!(text.contains("Approval not shown: "), "{text}");
    assert!(!text.contains("Approved by"), "{text}");
}

#[test]
fn without_a_decision_the_board_says_not_checked_and_with_one_it_stores_the_events() {
    let dir = repository("todo");
    let root = dir.path();
    let goal = show_json(root);
    assert!(goal["value"]["decision"]["value"].is_null());
    assert_eq!(goal["value"]["decision"]["missing"]["key"], "not_checked");
    // Add a decision through a merge, as any goal change.
    git(root, &["checkout", "-q", "-b", "plan/decision"]);
    let decision = "decision:\n  question_event: \"fleet:ITEM-12/evt-0041\"\n  answer_event: \"fleet:ITEM-12/evt-0042\"\n  answered_at: \"2026-12-26T09:15:00Z\"\n";
    write(
        root,
        "project-management/goal.md",
        &format!("{}{decision}---\n", GOAL.trim_end_matches("---\n")),
    );
    git(
        root,
        &["commit", "-q", "-am", "docs(goal): name the decision"],
    );
    git(root, &["checkout", "-q", "main"]);
    git(
        root,
        &[
            "merge",
            "-q",
            "--no-ff",
            "-m",
            "Merge pull request #12 from owner/plan/decision",
            "plan/decision",
        ],
    );
    let goal = show_json(root);
    let stored = &goal["value"]["decision"];
    assert!(stored["missing"].is_null(), "{stored}");
    assert_eq!(stored["value"]["question_event"], "fleet:ITEM-12/evt-0041");
    assert_eq!(stored["value"]["answer_event"], "fleet:ITEM-12/evt-0042");
    assert_eq!(stored["value"]["answered_at"], "2026-12-26T09:15:00Z");
}

#[cfg(unix)]
#[test]
fn board_export_output_replaces_the_target_and_never_writes_through_a_link() {
    let dir = repository("todo");
    let root = dir.path();
    let elsewhere = tempfile::tempdir().unwrap();
    let outside = elsewhere.path().join("kept.txt");
    std::fs::write(&outside, "outside\n").unwrap();
    let target = root.join("board.json");
    std::os::unix::fs::symlink(&outside, &target).unwrap();
    let out = codeflow(
        root,
        &[
            "board",
            "export",
            "--offline",
            "-o",
            target.to_str().unwrap(),
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "outside\n");
    let meta = std::fs::symlink_metadata(&target).unwrap();
    assert!(
        meta.file_type().is_file(),
        "the link is replaced by the board"
    );
    assert!(std::fs::read_to_string(&target)
        .unwrap()
        .contains("\"board/v1\""));
    // No temporary file stays beside the target.
    let left: Vec<_> = std::fs::read_dir(root)
        .unwrap()
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn a_goal_on_main_that_fails_goal_check_is_damaged_and_not_used() {
    let dir = repository("todo");
    let root = dir.path();
    // The goal on main names a task with no record: `goal check` refuses
    // it, so the board must not show it either.
    std::fs::remove_file(root.join("project-management/tasks/TSK-001.md")).unwrap();
    git(
        root,
        &["commit", "-q", "-am", "chore: drop the task record"],
    );
    let goal = show_json(root);
    assert!(goal["value"].is_null(), "{goal}");
    assert_eq!(goal["missing"]["key"], "goal_record_damaged");
    let detail = goal["missing"]["detail"].as_str().unwrap();
    assert!(detail.contains("fails goal check"), "{detail}");
    assert!(detail.contains("TSK-001"), "{detail}");
}

#[test]
fn a_direct_commit_on_main_approves_nothing() {
    let dir = repository("todo");
    let root = dir.path();
    write(
        root,
        "project-management/goal.md",
        &GOAL.replace("The board shows", "The board really shows"),
    );
    git(root, &["commit", "-q", "-am", "docs(goal): change on main"]);
    let goal = show_json(root);
    assert!(goal["value"]["approval"]["value"].is_null());
    assert_eq!(goal["value"]["approval"]["missing"]["key"], "no_approval");
}

#[test]
fn a_task_complete_in_its_record_without_a_merge_is_not_done() {
    let dir = repository("complete");
    let goal = show_json(dir.path());
    let board = &goal["value"]["deliveries"][0];
    assert_eq!(board["id"], "board");
    assert_ne!(board["state"]["value"], "done", "{board}");
    assert_ne!(goal["value"]["finished_when"][0]["state"]["value"], "done");
}

#[test]
fn two_deliveries_with_the_same_priority_and_date_are_ordered_by_id() {
    let dir = repository("todo");
    let goal = show_json(dir.path());
    assert_eq!(goal["value"]["next_delivery"]["value"], "board");
}

#[test]
fn a_moved_date_shows_its_first_date_and_the_number_of_moves() {
    let dir = repository("todo");
    let root = dir.path();
    git(root, &["checkout", "-q", "-b", "plan/move"]);
    let moved = GOAL.replacen(
        "      first: \"2026-12-28\"\n",
        "      first: \"2026-12-28\"\n      moves:\n        - to: \"2026-12-30\"\n          reason: \"the review found a fault\"\n        - to: \"2027-01-02\"\n          reason: \"the repair needs a new full test\"\n",
        1,
    );
    write(root, "project-management/goal.md", &moved);
    git(root, &["commit", "-q", "-am", "docs(goal): move the board"]);
    git(root, &["checkout", "-q", "main"]);
    git(
        root,
        &[
            "merge",
            "-q",
            "--no-ff",
            "-m",
            "Merge pull request #8 from owner/plan/move",
            "plan/move",
        ],
    );
    let text = stdout(&codeflow(root, &["goal", "show"]));
    assert!(
        text.contains("due 2027-01-02 (first 2026-12-28, moved 2 times)"),
        "{text}"
    );
}

#[test]
fn on_a_branch_show_keeps_the_version_on_main_and_names_the_proposal() {
    let dir = repository("todo");
    let root = dir.path();
    git(root, &["checkout", "-q", "-b", "plan/raise"]);
    write(
        root,
        "project-management/goal.md",
        &GOAL.replace(
            "priority: critical\n    due:\n      first: \"2026-12-28\"\n    proven_by",
            "priority: high\n    due:\n      first: \"2026-12-28\"\n    proven_by",
        ),
    );
    let goal = show_json(root);
    assert_eq!(
        goal["value"]["deliveries"][1]["priority"], "critical",
        "main's version is shown"
    );
    assert_eq!(
        goal["value"]["proposal"],
        "Goal change: later priority critical to high."
    );
    let text = stdout(&codeflow(root, &["goal", "show"]));
    assert!(
        text.starts_with(
            "1 change proposed, not approved yet: Goal change: later priority critical to high."
        ),
        "{text}"
    );
}

#[test]
fn a_standing_delivery_is_never_done_and_never_next() {
    let dir = repository("todo");
    let root = dir.path();
    // Add a standing delivery through a merge, as any goal change.
    git(root, &["checkout", "-q", "-b", "plan/upkeep"]);
    let with_upkeep = format!(
        "{}  - id: upkeep\n    outcome: \"Dependencies and guards stay current.\"\n    priority: low\n    standing: true\n---\n",
        GOAL.trim_end_matches("---\n")
    );
    write(root, "project-management/goal.md", &with_upkeep);
    git(
        root,
        &[
            "commit",
            "-q",
            "-am",
            "docs(goal): add the standing upkeep delivery",
        ],
    );
    git(root, &["checkout", "-q", "main"]);
    git(
        root,
        &[
            "merge",
            "-q",
            "--no-ff",
            "-m",
            "Merge pull request #10 from owner/plan/upkeep",
            "plan/upkeep",
        ],
    );
    // Finish every other delivery: merge TSK-001 and tag v2.0.0 on main.
    git(root, &["checkout", "-q", "-b", "task/TSK-001-board"]);
    write(root, "src/board.txt", "board\n");
    git(root, &["add", "-A"]);
    git(
        root,
        &["commit", "-q", "-m", "feat(board): build the board"],
    );
    git(root, &["checkout", "-q", "main"]);
    git(
        root,
        &[
            "merge",
            "-q",
            "--no-ff",
            "-m",
            "Merge pull request #11 from owner/task/TSK-001-board",
            "task/TSK-001-board",
        ],
    );
    git(root, &["tag", "v2.0.0"]);
    let goal = show_json(root);
    let deliveries = goal["value"]["deliveries"].as_array().unwrap();
    let upkeep = deliveries.iter().find(|d| d["id"] == "upkeep").unwrap();
    assert_eq!(upkeep["standing"], true);
    assert!(upkeep["due"].is_null());
    assert_eq!(upkeep["state"]["value"], "in_progress");
    assert_eq!(upkeep["state"]["reasons"][0]["key"], "standing");
    for other in deliveries.iter().filter(|d| d["id"] != "upkeep") {
        assert_eq!(other["standing"], false);
        assert_eq!(other["state"]["value"], "done", "{other}");
    }
    assert!(
        goal["value"]["next_delivery"]["value"].is_null(),
        "a standing delivery is never next"
    );
    let text = stdout(&codeflow(root, &["goal", "show"]));
    assert!(text.contains("[Standing] upkeep (low, ongoing)"), "{text}");
}

/// Git with a fixed author and committer time, so `as_of` (the committer
/// time of `main` offline) is known.
fn git_at(root: &Path, time: &str, args: &[&str]) {
    let out = with_env(&mut Command::new("git"))
        .env("GIT_AUTHOR_DATE", time)
        .env("GIT_COMMITTER_DATE", time)
        .args(args)
        .current_dir(root)
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn counts_show_measured_reported_or_unknown_and_never_make_a_state() {
    let dir = repository("todo");
    let root = dir.path();
    let before = show_json(root)["value"]["deliveries"][0]["state"].clone();
    git(root, &["checkout", "-q", "-b", "plan/counts"]);
    let count_entry = |name: &str, file: &str| {
        format!("      - name: {name}\n        wanted: 0\n        file: {file}\n")
    };
    let counts = [
        "    counts:\n".to_string(),
        count_entry("measured", "metrics/measured.json"),
        count_entry("reported", "metrics/reported.json"),
        count_entry("no-source", "metrics/no-source.json"),
        count_entry("old", "metrics/old.json"),
        count_entry("old-but-allowed", "metrics/old.json") + "        max_age_hours: 72\n",
        count_entry("missing", "metrics/missing.json"),
    ]
    .concat();
    let with_counts = GOAL.replacen(
        "    scope: [TSK-001]\n",
        &format!("    scope: [TSK-001]\n{counts}"),
        1,
    );
    write(root, "project-management/goal.md", &with_counts);
    write(
        root,
        "metrics/measured.json",
        r#"{"value": 5, "at": "2026-12-26T10:00:00Z", "by": {"command": "codeflow doctor --check deps"}}"#,
    );
    write(
        root,
        "metrics/reported.json",
        r#"{"value": 2, "at": "2026-12-26T09:00:00Z", "by": {"person": "Pat Example"}}"#,
    );
    write(
        root,
        "metrics/no-source.json",
        r#"{"value": 1, "at": "2026-12-26T09:00:00Z"}"#,
    );
    write(
        root,
        "metrics/old.json",
        r#"{"value": 9, "at": "2026-12-24T11:00:00Z", "by": {"file": "reports/deps.txt"}}"#,
    );
    git(root, &["add", "-A"]);
    git_at(
        root,
        "2026-12-26T12:00:00Z",
        &["commit", "-q", "-m", "docs(goal): add counts"],
    );
    git(root, &["checkout", "-q", "main"]);
    git_at(
        root,
        "2026-12-26T12:00:00Z",
        &[
            "merge",
            "-q",
            "--no-ff",
            "-m",
            "Merge pull request #12 from owner/plan/counts",
            "plan/counts",
        ],
    );

    let goal = show_json(root);
    let board = &goal["value"]["deliveries"][0];
    let count = |name: &str| {
        board["counts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == name)
            .unwrap()
            .clone()
    };
    // A number from a count file is reported, even when the file names the
    // command that produced it: this program did not count it.
    let measured = count("measured");
    assert_eq!(measured["trust"], "reported");
    assert_eq!(measured["now"]["value"]["value"], 5);
    assert_eq!(
        measured["now"]["value"]["by_command"],
        "codeflow doctor --check deps"
    );
    assert_eq!(measured["max_age_hours"], 24);
    let reported = count("reported");
    assert_eq!(reported["trust"], "reported");
    assert_eq!(reported["now"]["value"]["value"], 2);
    assert!(
        !goal.to_string().contains("Pat Example"),
        "no person's name before the people setting"
    );
    for (name, key) in [
        ("no-source", "no_count"),
        ("missing", "no_count"),
        ("old", "source_old"),
    ] {
        let unknown = count(name);
        assert_eq!(unknown["trust"], "unknown", "{name}");
        assert!(unknown["now"]["value"].is_null(), "{name}");
        assert_eq!(unknown["now"]["missing"]["key"], key, "{name}");
    }
    assert_eq!(count("old-but-allowed")["trust"], "reported");
    assert!(
        !goal.to_string().contains("\"trust\":\"measured\""),
        "no count is measured: CodeFlow counts none itself"
    );
    assert_eq!(board["state"], before, "a count never makes a state");
    let text = stdout(&codeflow(root, &["goal", "show"]));
    assert!(
        text.contains(
            "count reported: 2 (Reported in metrics/reported.json, typed by a person, at 2026-12-26T09:00:00Z); wanted 0"
        ),
        "{text}"
    );
    assert!(
        text.contains("count measured: 5 (Reported in metrics/measured.json, from codeflow doctor --check deps, at "),
        "{text}"
    );
    assert!(!text.contains("Measured"), "{text}");
    assert!(text.contains("count no-source: Unknown ("), "{text}");
}

#[test]
fn a_moved_due_date_counts_only_after_the_merge_on_main() {
    let dir = repository("todo");
    let root = dir.path();
    git(root, &["checkout", "-q", "-b", "plan/move-board"]);
    let moved = GOAL.replacen(
        "      first: \"2026-12-28\"\n",
        "      first: \"2026-12-28\"\n      moves:\n        - to: \"2026-12-30\"\n          reason: \"the review found a fault\"\n",
        1,
    );
    write(root, "project-management/goal.md", &moved);
    git(
        root,
        &[
            "commit",
            "-q",
            "-am",
            "docs(goal): propose a move of the board",
        ],
    );
    let check = codeflow(root, &["goal", "check"]);
    assert_eq!(check.status.code(), Some(0), "{}", stdout(&check));
    assert!(
        stdout(&check).contains(
            "Goal change: board due 2026-12-28 to 2026-12-30 (move 1: the review found a fault)."
        ),
        "{}",
        stdout(&check)
    );
    let goal = show_json(root);
    assert_eq!(
        goal["value"]["deliveries"][0]["due"]["current"], "2026-12-28",
        "the date on main stands"
    );
    git(root, &["checkout", "-q", "main"]);
    git(
        root,
        &[
            "merge",
            "-q",
            "--no-ff",
            "-m",
            "Merge pull request #9 from owner/plan/move-board",
            "plan/move-board",
        ],
    );
    let goal = show_json(root);
    assert_eq!(
        goal["value"]["deliveries"][0]["due"]["current"], "2026-12-30",
        "the move counts after the merge"
    );
    assert!(goal["value"]["approval"]["value"].is_null());
    let detail = goal["value"]["approval"]["missing"]["detail"]
        .as_str()
        .unwrap();
    assert!(detail.contains("pull request #9"), "{detail}");
}

#[test]
fn on_a_branch_check_compares_with_main_and_prints_the_change() {
    let dir = repository("todo");
    let root = dir.path();
    git(root, &["checkout", "-q", "-b", "plan/first-date"]);
    write(
        root,
        "project-management/goal.md",
        &GOAL.replacen("first: \"2026-12-28\"", "first: \"2026-12-31\"", 1),
    );
    let out = codeflow(root, &["goal", "check"]);
    assert_eq!(out.status.code(), Some(1));
    let text = stdout(&out);
    assert!(text.contains("refused (first_date_changed)"), "{text}");
    git(
        root,
        &["checkout", "-q", "--", "project-management/goal.md"],
    );
    let out = codeflow(root, &["goal", "check"]);
    assert_eq!(out.status.code(), Some(0), "{}", stdout(&out));
}

#[test]
fn on_main_check_reads_the_record_alone() {
    let dir = repository("todo");
    let out = codeflow(dir.path(), &["goal", "check", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", stdout(&out));
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(report["approved_ref"].is_null());
    assert!(report["change"].is_null());
}

#[test]
fn without_main_the_goal_is_unknown_with_its_reason() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "-b", "trunk"]);
    write(root, "project-management/goal.md", GOAL);
    write(
        root,
        "project-management/tasks/TSK-001.md",
        &TASK.replace("STATUS", "todo"),
    );
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "chore: start"]);
    let goal = show_json(root);
    assert!(goal["value"].is_null());
    assert_eq!(goal["missing"]["key"], "no_goal_record");
}

#[test]
fn without_a_record_on_main_the_reason_names_the_file_the_ref_and_the_commit() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "-b", "main"]);
    write(
        root,
        "project-management/tasks/TSK-001.md",
        &TASK.replace("STATUS", "todo"),
    );
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "chore: start"]);
    let tip = git(root, &["rev-parse", "main"]);
    let goal = show_json(root);
    assert_eq!(goal["missing"]["key"], "no_goal_record");
    assert_eq!(
        goal["missing"]["detail"],
        format!(
            "no project-management/goal.md on refs/heads/main at {}",
            &tip[..12]
        )
    );
    // A record only in the working tree is named as a proposal after it.
    write(root, "project-management/goal.md", GOAL);
    let goal = show_json(root);
    let detail = goal["missing"]["detail"].as_str().unwrap().to_string();
    assert!(
        detail.starts_with(&format!(
            "no project-management/goal.md on refs/heads/main at {}; proposed here: ",
            &tip[..12]
        )),
        "{detail}"
    );
}

#[test]
fn a_shallow_clone_gives_an_unknown_approval() {
    let dir = repository("todo");
    let clone = tempfile::tempdir().unwrap();
    let source = format!("file://{}", dir.path().display());
    codeflow_fixture::clone(clone.path(), &source, ".")
        .depth(1)
        .run();
    let goal = show_json(clone.path());
    let approval = &goal["value"]["approval"];
    assert!(approval["value"].is_null(), "{approval}");
    assert_eq!(approval["missing"]["key"], "shallow_history");
}

#[test]
fn check_with_windows_line_ends_passes() {
    let dir = repository("todo");
    let root = dir.path();
    write(
        root,
        "project-management/goal.md",
        &GOAL.replace('\n', "\r\n"),
    );
    let out = codeflow(root, &["goal", "check", "--base", "main"]);
    assert_eq!(out.status.code(), Some(0), "{}", stdout(&out));
}
