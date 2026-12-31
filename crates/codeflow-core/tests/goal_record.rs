//! The goal record `project-management/goal.md`: its parser and the checks
//! of `codeflow goal check` that need no repository. Each test names the
//! refusal key it expects, so a check that refuses for another reason, or
//! not at all, fails.

use codeflow_core::board::goal::{self, RecordFacts, Records};
use codeflow_core::board::model::{GoalErrorKey, GoalRecord};

const GOOD: &str = r#"---
statement: "A person can trust what the program reports."
finished_when:
  - id: board-released
    text: "The board is in a release."
    proven_by: [TSK-001, "release:v1.0.0"]
deliveries:
  - id: board
    outcome: "The board export is on main."
    priority: critical
    due:
      first: "2026-12-28"
    scope: [TSK-001]
  - id: "1.0.0"
    outcome: "Version 1.0.0 is published."
    priority: high
    due:
      first: "2026-12-29"
    scope: [EPC-001]
    proven_by: ["release:v1.0.0"]
---
"#;

fn records() -> Records {
    let mut records = Records::default();
    records
        .tasks
        .insert("TSK-001".into(), RecordFacts::default());
    records.tasks.insert(
        "TSK-002".into(),
        RecordFacts {
            epic: Some("EPC-001".into()),
            delivery_keys: Vec::new(),
        },
    );
    records
        .epics
        .insert("EPC-001".into(), RecordFacts::default());
    records
}

fn keys(text: &str) -> Vec<GoalErrorKey> {
    let report = goal::check_text(text, &records(), None, None);
    report.problems.iter().map(|problem| problem.key).collect()
}

fn parsed(text: &str) -> GoalRecord {
    goal::parse(text).expect("the record parses")
}

#[test]
fn a_good_record_passes() {
    let report = goal::check_text(GOOD, &records(), None, None);
    assert!(report.passed(), "{:?}", report.problems);
}

#[test]
fn an_empty_file_is_refused() {
    assert_eq!(keys(""), vec![GoalErrorKey::EmptyRecord]);
    assert_eq!(keys("\n  \n"), vec![GoalErrorKey::EmptyRecord]);
    assert_eq!(
        keys("---\n# only a comment\n---\n"),
        vec![GoalErrorKey::EmptyRecord]
    );
}

#[test]
fn a_typed_state_is_refused_wherever_it_stands() {
    let at_delivery = GOOD.replace(
        "    priority: high\n",
        "    priority: high\n    state: done\n",
    );
    let problems = goal::check_text(&at_delivery, &records(), None, None).problems;
    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0].key, GoalErrorKey::TypedState);
    assert_eq!(problems[0].place, "deliveries[1.0.0].state");
    let at_top = GOOD.replace("statement:", "status: finished\nstatement:");
    assert_eq!(keys(&at_top), vec![GoalErrorKey::TypedState]);
    let in_condition = GoalRecordText::condition_key("done: true");
    assert_eq!(keys(&in_condition), vec![GoalErrorKey::TypedState]);
}

#[test]
fn a_typed_approval_is_refused() {
    for key in [
        "approved_by: someone",
        "approved_at: \"2026-12-25T00:00:00Z\"",
        "version: 3",
    ] {
        let text = GOOD.replace("statement:", &format!("{key}\nstatement:"));
        assert_eq!(keys(&text), vec![GoalErrorKey::TypedState], "{key}");
    }
}

#[test]
fn an_unknown_key_is_refused() {
    let text = GOOD.replace(
        "    priority: high\n",
        "    priority: high\n    owner: someone\n",
    );
    assert_eq!(keys(&text), vec![GoalErrorKey::UnknownField]);
}

#[test]
fn a_key_written_twice_is_refused() {
    let text = GOOD.replace(
        "    priority: high\n",
        "    priority: high\n    priority: low\n",
    );
    assert_eq!(keys(&text), vec![GoalErrorKey::Parse]);
}

#[test]
fn a_double_id_is_refused() {
    let text = GOOD.replace("id: \"1.0.0\"", "id: board");
    assert!(keys(&text).contains(&GoalErrorKey::DuplicateId));
    let shared = GOOD.replace("id: board-released", "id: board");
    assert!(keys(&shared).contains(&GoalErrorKey::DuplicateId));
}

#[test]
fn a_task_that_does_not_exist_is_refused() {
    let text = GOOD.replace("scope: [TSK-001]", "scope: [TSK-999]");
    assert_eq!(keys(&text), vec![GoalErrorKey::NoRecord]);
    let proof = GOOD.replace("proven_by: [TSK-001,", "proven_by: [\"merge:TSK-998\",");
    assert_eq!(keys(&proof), vec![GoalErrorKey::NoRecord]);
}

#[test]
fn a_moved_date_without_a_reason_is_refused() {
    let text = GOOD.replace(
        "      first: \"2026-12-29\"\n",
        "      first: \"2026-12-29\"\n      moves:\n        - to: \"2026-12-30\"\n          reason: \"\"\n",
    );
    assert_eq!(keys(&text), vec![GoalErrorKey::MoveWithoutReason]);
    let no_key = GOOD.replace(
        "      first: \"2026-12-29\"\n",
        "      first: \"2026-12-29\"\n      moves:\n        - to: \"2026-12-30\"\n",
    );
    assert_eq!(keys(&no_key), vec![GoalErrorKey::MoveWithoutReason]);
}

#[test]
fn a_date_that_does_not_exist_is_refused() {
    let text = GOOD.replace("\"2026-12-29\"", "\"2026-02-30\"");
    assert_eq!(keys(&text), vec![GoalErrorKey::BadDate]);
    let shape = GOOD.replace("\"2026-12-29\"", "\"29 December\"");
    assert_eq!(keys(&shape), vec![GoalErrorKey::BadDate]);
}

#[test]
fn a_proof_of_an_unknown_form_is_refused() {
    let text = GOOD.replace("\"release:v1.0.0\"]\n---", "\"approved:yes\"]\n---");
    assert_eq!(keys(&text), vec![GoalErrorKey::BadProof]);
    let merge = GOOD.replace("\"release:v1.0.0\"]\n---", "\"merge:abc123\"]\n---");
    assert_eq!(keys(&merge), vec![GoalErrorKey::BadProof]);
}

#[test]
fn a_delivery_without_scope_and_proof_is_refused_and_one_with_proof_passes() {
    let neither = GOOD.replace(
        "    scope: [EPC-001]\n    proven_by: [\"release:v1.0.0\"]\n",
        "",
    );
    assert_eq!(keys(&neither), vec![GoalErrorKey::EmptyScope]);
    let proof_only = GOOD.replace("    scope: [EPC-001]\n", "");
    assert!(keys(&proof_only).is_empty());
}

const STANDING: &str = "  - id: upkeep\n    outcome: \"Dependencies and guards stay current.\"\n    priority: low\n    standing: true\n";

#[test]
fn a_standing_delivery_passes_without_scope_or_proof() {
    let with_standing = format!("{}{STANDING}---\n", GOOD.trim_end_matches("---\n"));
    assert!(
        keys(&with_standing).is_empty(),
        "{:?}",
        keys(&with_standing)
    );
    assert!(parsed(&with_standing).deliveries[2].standing);
}

#[test]
fn an_ordinary_delivery_with_an_empty_scope_is_still_refused() {
    let ordinary = STANDING.replace("    standing: true\n", "");
    let text = format!("{}{ordinary}---\n", GOOD.trim_end_matches("---\n"));
    assert_eq!(keys(&text), vec![GoalErrorKey::EmptyScope]);
    let not_standing = STANDING.replace("standing: true", "standing: false");
    let text = format!("{}{not_standing}---\n", GOOD.trim_end_matches("---\n"));
    assert_eq!(keys(&text), vec![GoalErrorKey::EmptyScope]);
}

#[test]
fn a_standing_delivery_with_a_due_date_is_refused() {
    let dated = STANDING.replace(
        "    standing: true\n",
        "    standing: true\n    due:\n      first: \"2027-01-31\"\n",
    );
    let text = format!("{}{dated}---\n", GOOD.trim_end_matches("---\n"));
    assert_eq!(keys(&text), vec![GoalErrorKey::StandingWithDue]);
}

const COUNT: &str = "    counts:\n      - name: open-alerts\n        wanted: 0\n        file: metrics/open-alerts.json\n";

fn with_counts(counts: &str) -> String {
    format!("{}{STANDING}{counts}---\n", GOOD.trim_end_matches("---\n"))
}

#[test]
fn a_count_passes_and_its_age_limit_defaults_to_none_in_the_record() {
    let text = with_counts(COUNT);
    assert!(keys(&text).is_empty(), "{:?}", keys(&text));
    let count = &parsed(&text).deliveries[2].counts[0];
    assert_eq!(
        (count.name.as_str(), count.wanted, count.file.as_str()),
        ("open-alerts", 0, "metrics/open-alerts.json")
    );
    assert_eq!(count.max_age_hours, None);
    let limited = with_counts(&format!("{COUNT}        max_age_hours: 48\n"));
    assert!(keys(&limited).is_empty());
}

#[test]
fn a_bad_count_is_refused() {
    for (change, why) in [
        (COUNT.replace("open-alerts\n", "Open Alerts\n"), "bad name"),
        (
            COUNT.replace("metrics/open-alerts.json", "../secrets.json"),
            "path outside",
        ),
        (
            COUNT.replace("metrics/open-alerts.json", "/etc/count.json"),
            "absolute path",
        ),
        (format!("{COUNT}        max_age_hours: 0\n"), "age limit 0"),
        (
            format!(
                "{COUNT}      - name: open-alerts\n        wanted: 1\n        file: other.json\n"
            ),
            "name twice",
        ),
    ] {
        assert_eq!(
            keys(&with_counts(&change)),
            vec![GoalErrorKey::BadCount],
            "{why}"
        );
    }
}

#[test]
fn a_count_with_a_negative_or_typed_state_is_refused_by_the_record_form() {
    let negative = with_counts(&COUNT.replace("wanted: 0", "wanted: -1"));
    assert_eq!(keys(&negative), vec![GoalErrorKey::Parse]);
    let typed = with_counts(&format!("{COUNT}        status: green\n"));
    assert_eq!(keys(&typed), vec![GoalErrorKey::TypedState]);
}

#[test]
fn the_papers_count_with_a_limit_of_72_hours_passes() {
    let papers = "    counts:\n      - name: papers\n        wanted: 1\n        file: docs/plan/counts/papers.json\n        max_age_hours: 72\n";
    let text = with_counts(papers);
    assert!(keys(&text).is_empty(), "{:?}", keys(&text));
    let count = &parsed(&text).deliveries[2].counts[0];
    assert_eq!(
        (count.file.as_str(), count.max_age_hours),
        ("docs/plan/counts/papers.json", Some(72))
    );
}

const DECISION: &str = "decision:\n  question_event: \"fleet:ITEM-12/evt-0041\"\n  answer_event: \"fleet:ITEM-12/evt-0042\"\n  answered_at: \"2026-12-26T09:15:00Z\"\n";

fn with_decision(decision: &str) -> String {
    format!("{}{decision}---\n", GOOD.trim_end_matches("---\n"))
}

#[test]
fn a_decision_passes_and_is_stored_as_written() {
    let text = with_decision(DECISION);
    assert!(keys(&text).is_empty(), "{:?}", keys(&text));
    let decision = parsed(&text).decision.expect("the decision is read");
    assert_eq!(decision.question_event, "fleet:ITEM-12/evt-0041");
    assert_eq!(decision.answer_event, "fleet:ITEM-12/evt-0042");
    assert_eq!(decision.answered_at, "2026-12-26T09:15:00Z");
    assert!(parsed(GOOD).decision.is_none());
}

#[test]
fn a_decision_of_the_wrong_form_is_refused() {
    for (change, why) in [
        (
            DECISION.replace("fleet:ITEM-12/evt-0041", "ITEM-12/evt-0041"),
            "no source",
        ),
        (
            DECISION.replace("fleet:ITEM-12/evt-0041", "fleet:ITEM-12"),
            "no event",
        ),
        (
            DECISION.replace("fleet:ITEM-12/evt-0041", "Fleet:ITEM-12/evt-0041"),
            "source in capitals",
        ),
        (
            DECISION.replace("fleet:ITEM-12/evt-0041", "fleet:ITEM 12/evt-0041"),
            "space in the item",
        ),
        (
            DECISION.replace("fleet:ITEM-12/evt-0041", "fleet:ITEM-12/evt/0041"),
            "second slash",
        ),
        (DECISION.replace("evt-0042", "evt-0041"), "same event twice"),
        (
            DECISION.replace("2026-12-26T09:15:00Z", "2026-12-26T10:15:00+01:00"),
            "time not UTC",
        ),
    ] {
        assert_eq!(
            keys(&with_decision(&change)),
            vec![GoalErrorKey::BadDecision],
            "{why}"
        );
    }
}

#[test]
fn a_device_key_is_refused_anywhere_in_the_record() {
    for (line, why) in [
        (
            format!("{DECISION}  device_id: \"A1B2\"\n"),
            "device id in the decision",
        ),
        (
            format!("{DECISION}  device_name: \"desk phone\"\n"),
            "device name in the decision",
        ),
        ("device: \"desk phone\"\n".to_string(), "device at the top"),
    ] {
        assert_eq!(
            keys(&with_decision(&line)),
            vec![GoalErrorKey::BadDecision],
            "{why}"
        );
    }
}

#[test]
fn a_decision_with_an_unknown_key_is_refused() {
    let text = with_decision(&format!("{DECISION}  answered_by: \"someone\"\n"));
    assert_eq!(keys(&text), vec![GoalErrorKey::UnknownField]);
}

#[test]
fn the_change_line_names_an_added_and_a_changed_decision() {
    let without = parsed(GOOD);
    let with = parsed(&with_decision(DECISION));
    assert_eq!(
        goal::change_line(Some(&without), &with),
        "Goal change: a decision by question and answer is added."
    );
    let later = parsed(&with_decision(&DECISION.replace("09:15:00Z", "11:00:00Z")));
    assert_eq!(
        goal::change_line(Some(&with), &later),
        "Goal change: the decision by question and answer changes."
    );
    assert_eq!(
        goal::change_line(Some(&with), &without),
        "Goal change: the decision by question and answer is removed."
    );
}

#[test]
fn the_change_line_names_a_new_count_and_a_changed_wanted_number() {
    let before = parsed(&with_counts(COUNT));
    let after = parsed(&with_counts(&COUNT.replace("wanted: 0", "wanted: 3")));
    assert_eq!(
        goal::change_line(Some(&before), &after),
        "Goal change: upkeep count open-alerts wanted 0 to 3."
    );
    let none = parsed(&with_counts(""));
    assert_eq!(
        goal::change_line(Some(&none), &before),
        "Goal change: upkeep adds count open-alerts (wanted 0)."
    );
}

#[test]
fn a_delivery_without_a_due_date_passes() {
    let text = GOOD.replace("    due:\n      first: \"2026-12-29\"\n", "");
    assert!(keys(&text).is_empty());
}

#[test]
fn a_due_date_in_the_past_passes() {
    let text = GOOD.replace("\"2026-12-29\"", "\"2001-01-01\"");
    assert!(keys(&text).is_empty());
}

#[test]
fn the_same_work_in_two_deliveries_is_refused() {
    let text = GOOD.replace("scope: [EPC-001]", "scope: [TSK-001]");
    assert_eq!(keys(&text), vec![GoalErrorKey::DuplicateScope]);
}

#[test]
fn a_task_in_one_delivery_and_its_epic_in_another_is_refused() {
    let text = GOOD.replace("scope: [TSK-001]", "scope: [TSK-001, TSK-002]");
    assert_eq!(keys(&text), vec![GoalErrorKey::TaskInTwoDeliveries]);
}

#[test]
fn a_fact_said_in_the_goal_record_and_in_the_epic_is_refused() {
    let mut records = records();
    records.epics.insert(
        "EPC-001".into(),
        RecordFacts {
            epic: None,
            delivery_keys: vec!["priority".into()],
        },
    );
    let problems = goal::check_text(GOOD, &records, None, None).problems;
    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0].key, GoalErrorKey::SaidTwice);
    assert!(problems[0].detail.contains("EPC-001 carries priority"));
}

#[test]
fn text_below_the_front_matter_is_refused() {
    let text = format!("{GOOD}\n4.3.0 is done.\n");
    assert_eq!(keys(&text), vec![GoalErrorKey::TextAfterFrontMatter]);
}

#[test]
fn windows_line_ends_read_the_same_as_unix_line_ends() {
    let windows = GOOD.replace('\n', "\r\n");
    assert_eq!(parsed(&windows), parsed(GOOD));
    assert!(keys(&windows).is_empty());
}

#[test]
fn a_changed_first_date_is_refused_against_main() {
    let proposed = GOOD.replace("\"2026-12-29\"", "\"2026-12-31\"");
    let report = goal::check_text(&proposed, &records(), Some("refs/heads/main"), Some(GOOD));
    let keys: Vec<_> = report.problems.iter().map(|problem| problem.key).collect();
    assert_eq!(keys, vec![GoalErrorKey::FirstDateChanged]);
}

#[test]
fn a_rewritten_move_is_refused_against_main() {
    let moved = |reason: &str| {
        GOOD.replace(
            "      first: \"2026-12-29\"\n",
            &format!("      first: \"2026-12-29\"\n      moves:\n        - to: \"2026-12-30\"\n          reason: \"{reason}\"\n"),
        )
    };
    let approved = moved("the review found a fault");
    let report = goal::check_text(
        &moved("another reason"),
        &records(),
        Some("main"),
        Some(&approved),
    );
    assert_eq!(report.problems[0].key, GoalErrorKey::MoveChanged);
    let report = goal::check_text(GOOD, &records(), Some("main"), Some(&approved));
    assert_eq!(report.problems[0].key, GoalErrorKey::MoveChanged);
}

#[test]
fn a_move_with_a_reason_passes_and_the_change_line_names_it() {
    let proposed = GOOD.replace(
        "      first: \"2026-12-29\"\n",
        "      first: \"2026-12-29\"\n      moves:\n        - to: \"2026-12-30\"\n          reason: \"the full test failed on the merged commit\"\n",
    );
    let report = goal::check_text(&proposed, &records(), Some("main"), Some(GOOD));
    assert!(report.passed(), "{:?}", report.problems);
    assert_eq!(
        report.change.as_deref(),
        Some("Goal change: 1.0.0 due 2026-12-29 to 2026-12-30 (move 1: the full test failed on the merged commit).")
    );
}

#[test]
fn the_change_line_names_added_and_removed_deliveries_and_a_first_record() {
    let approved = parsed(GOOD);
    let mut proposed = approved.clone();
    proposed.deliveries.remove(0);
    assert_eq!(
        goal::change_line(Some(&approved), &proposed),
        "Goal change: delivery board is removed."
    );
    assert_eq!(
        goal::change_line(None, &approved),
        "Goal change: a first goal record is proposed, with 1 condition and 2 deliveries."
    );
    assert_eq!(
        goal::change_line(Some(&approved), &approved),
        "Goal change: none."
    );
}

#[test]
fn a_main_that_exists_but_names_no_commit_stops_the_check() {
    let dir = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(dir.path()).unwrap();
    std::fs::create_dir_all(dir.path().join("project-management")).unwrap();
    std::fs::write(dir.path().join(goal::GOAL_PATH), GOOD).unwrap();
    // Before, a main that could not be read was passed over, and the check
    // ran without the comparison with the approved goal.
    let blob = repo.blob(b"not a commit").unwrap();
    repo.reference("refs/remotes/origin/main", blob, true, "test")
        .unwrap();
    let refusal = goal::check(dir.path(), None).unwrap_err();
    assert!(
        refusal.starts_with("refs/remotes/origin/main does not name a commit"),
        "{refusal}"
    );
}

#[cfg(unix)]
#[test]
fn a_record_whose_file_name_is_not_utf8_is_named_as_damaged() {
    use std::os::unix::ffi::OsStrExt;
    let dir = tempfile::tempdir().unwrap();
    let tasks = dir.path().join("project-management/tasks");
    std::fs::create_dir_all(&tasks).unwrap();
    // Some file systems and sandbox profiles cannot create the name.
    if std::fs::write(
        tasks.join(std::ffi::OsStr::from_bytes(b"TSK-001\xff.md")),
        "---\nid: TSK-001\n---\n",
    )
    .is_err()
    {
        return;
    }
    let records = Records::read(dir.path()).unwrap();
    assert!(records.tasks.is_empty(), "{:?}", records.tasks);
    assert_eq!(
        records.damaged,
        vec![
            "project-management/tasks/TSK-001\\xff.md: the file name is not UTF-8; \
             CodeFlow reads a record only by a name it can match"
                .to_string()
        ]
    );
}

/// Builds the condition variant of [`GOOD`] with one extra key.
struct GoalRecordText;

impl GoalRecordText {
    fn condition_key(line: &str) -> String {
        GOOD.replace(
            "    text: \"The board is in a release.\"\n",
            &format!("    text: \"The board is in a release.\"\n    {line}\n"),
        )
    }
}
