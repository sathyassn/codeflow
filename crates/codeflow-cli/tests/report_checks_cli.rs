//! End-to-end tests for `codeflow report checks` (TSK-1845).
#![cfg(unix)]

#[allow(dead_code)]
#[path = "support/drain_pipe.rs"]
mod drain_pipe;

use std::fmt::Write as _;
use std::path::Path;
use std::process::{Command, Output};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use codeflow_core::board::schema::errors_against;
use codeflow_core::hooks::rfc3339_from_unix;
use serde_json::Value;

const CHECKS_SCHEMA: &str = include_str!("../../codeflow-core/schemas/checks-v1.schema.json");

fn init_repo() -> (tempfile::TempDir, tempfile::TempDir) {
    let repo = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let out = Command::new("git")
        .args(["init", "-q", "-b", "main"])
        .current_dir(repo.path())
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .output()
        .expect("git init runs");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    (repo, home)
}

fn run_checks(root: &Path, home: &Path, args: &[&str]) -> Output {
    let empty_path = tempfile::tempdir().unwrap();
    Command::new(env!("CARGO_BIN_EXE_codeflow"))
        .args(["report", "checks"])
        .args(args)
        .current_dir(root)
        .env("PATH", empty_path.path())
        .env("CODEFLOW_HOME", home)
        .env("CARGO_TARGET_DIR", root.join("target"))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .output()
        .expect("codeflow report checks runs")
}

fn run_ceremony(root: &Path, home: &Path, args: &[&str]) -> Output {
    let empty_path = tempfile::tempdir().unwrap();
    Command::new(env!("CARGO_BIN_EXE_codeflow"))
        .args(["report", "ceremony"])
        .args(args)
        .current_dir(root)
        .env("PATH", empty_path.path())
        .env("CODEFLOW_HOME", home)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .output()
        .expect("codeflow report ceremony runs")
}

fn write_refusals(root: &Path, lines: &[&str]) {
    let dir = root.join(".git/codeflow/ledger/refusals");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("refusals.jsonl"), lines.join("\n") + "\n").unwrap();
}

fn write_run_json(dir: &Path, run_id: &str, body: &str, mtime_epoch_secs: u64) {
    let run_dir = dir.join(run_id);
    std::fs::create_dir_all(&run_dir).unwrap();
    let path = run_dir.join("run.json");
    std::fs::write(&path, body).unwrap();
    let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
    let when = UNIX_EPOCH + Duration::from_secs(mtime_epoch_secs);
    file.set_modified(when).unwrap();
}

fn assert_matches_schema(doc: &Value) {
    let schema: Value = serde_json::from_str(CHECKS_SCHEMA).expect("valid checks schema");
    let errors = errors_against(&schema, doc);
    assert!(
        errors.is_empty(),
        "JSON failed checks/v1 schema:\n{}\nDocument:\n{}",
        errors.join("\n"),
        serde_json::to_string_pretty(doc).unwrap()
    );
    assert_only_window_until_may_be_null(doc, "$");
}

fn assert_only_window_until_may_be_null(value: &Value, path: &str) {
    match value {
        Value::Null => {
            assert_eq!(
                path, "$.window.until",
                "only window.until may be null, found null at {path}"
            );
        }
        Value::Object(map) => {
            for (key, inner) in map {
                assert_only_window_until_may_be_null(inner, &format!("{path}.{key}"));
            }
        }
        Value::Array(items) => {
            for (index, inner) in items.iter().enumerate() {
                assert_only_window_until_may_be_null(inner, &format!("{path}[{index}]"));
            }
        }
        Value::String(text) => {
            assert!(!text.is_empty(), "empty string field at {path}");
        }
        Value::Bool(_) | Value::Number(_) => {}
    }
}

fn stdout_ok(out: &Output) -> String {
    assert_eq!(
        out.status.code(),
        Some(0),
        "expected exit 0, got {:?}\nstdout:\n{}\nstderr:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).to_string()
}

/// The gate runs the counts test reads: a quick and an essential run in
/// the checkout, a full run in both places (counted once), a full run only
/// in the home, and one before the window.
fn write_gate_runs(repo: &Path, home: &Path) {
    let in_window_secs = codeflow_core::coord::parse_time("2026-09-10T12:00:00Z").unwrap();
    let old_secs = codeflow_core::coord::parse_time("2026-09-01T12:00:00Z").unwrap();

    let local_gate = repo.join("target/codeflow-gate");
    let durable_gate = codeflow_core::board::export::gate_runs_dir(repo, home);

    // Quick run (passed, 1200ms) in target/codeflow-gate.
    write_run_json(
        &local_gate,
        "run-quick-1",
        r#"{"schema_version":2,"run_id":"run-quick-1","started_at":"2026-09-10T12:00:00Z","mode":"quick","passed":true,"outcomes":[{"name":"rust-quick","state":"passed","duration_ms":1200}]}"#,
        in_window_secs,
    );
    // Essential run (failed, 3500ms) in target/codeflow-gate.
    write_run_json(
        &local_gate,
        "run-ess-1",
        r#"{"schema_version":2,"run_id":"run-ess-1","started_at":"2026-09-10T12:01:00Z","mode":"essential","passed":false,"outcomes":[{"name":"rust-a","state":"passed","duration_ms":2000},{"name":"rust-b","state":"failed","duration_ms":1500}]}"#,
        in_window_secs + 60,
    );
    // Full run present in BOTH target/codeflow-gate and home gate-runs: counted ONCE (10_000ms).
    let full_json = r#"{"schema_version":2,"run_id":"run-full-dup","started_at":"2026-09-10T12:02:00Z","mode":"full","passed":true,"outcomes":[{"name":"rust-full","state":"passed","duration_ms":10000}]}"#;
    write_run_json(&local_gate, "run-full-dup", full_json, in_window_secs + 120);
    write_run_json(
        &durable_gate,
        "run-full-dup",
        full_json,
        in_window_secs + 120,
    );
    // Durable-only full run (failed, 5000ms) in home gate-runs.
    write_run_json(
        &durable_gate,
        "run-full-home",
        r#"{"schema_version":2,"run_id":"run-full-home","started_at":"2026-09-10T12:03:00Z","mode":"full","passed":false,"outcomes":[{"name":"rust-full","state":"failed","duration_ms":5000}]}"#,
        in_window_secs + 180,
    );
    // Old run before window: excluded.
    write_run_json(
        &durable_gate,
        "run-old",
        r#"{"schema_version":2,"run_id":"run-old","started_at":"2026-09-01T12:00:00Z","mode":"full","passed":true,"outcomes":[{"name":"rust-full","state":"passed","duration_ms":99999}]}"#,
        old_secs,
    );
}

#[test]
fn known_counts_repeats_ordering_and_test_runs() {
    let (repo, home) = init_repo();
    write_refusals(
        repo.path(),
        &[
            r#"{"event":"refusal_recording_started","timestamp":"2026-09-01T00:00:00Z"}"#,
            // Outside window (before 2026-09-10).
            r#"{"event":"refusal","timestamp":"2026-09-05T10:00:00Z","plane":"git-guard","level":"block","rules":["git.commit_to_protected"]}"#,
            // Rule A: git.push_to_protected -> 3 stops (2 guard, 1 hook);
            // 10:00, 10:05 (+1 repeat, 5m), 10:15 (+1 repeat, 10m exactly).
            r#"{"event":"refusal","timestamp":"2026-09-10T10:00:00Z","plane":"git-guard","level":"block","rules":["git.push_to_protected"]}"#,
            r#"{"event":"refusal","timestamp":"2026-09-10T10:05:00Z","plane":"pre-push","level":"block","rules":["git.push_to_protected"]}"#,
            r#"{"event":"refusal","timestamp":"2026-09-10T10:15:00Z","plane":"git-guard","level":"block","rules":["git.push_to_protected"]}"#,
            // Rule B: edit.protected_path -> 2 stops (both guard);
            // 11:00, 11:10:01 (601s > 10m -> 0 repeats).
            r#"{"event":"refusal","timestamp":"2026-09-10T11:00:00Z","plane":"edit-guard","level":"block","rules":["edit.protected_path"]}"#,
            r#"{"event":"refusal","timestamp":"2026-09-10T11:10:01Z","plane":"edit-guard","level":"block","rules":["edit.protected_path"]}"#,
            // Rule C: git.commit_format -> 1 stop (hook), 0 repeats.
            r#"{"event":"refusal","timestamp":"2026-09-10T12:00:00Z","plane":"commit-msg","level":"block","rules":["git.commit_format"]}"#,
            // Warn-level event: never counted.
            r#"{"event":"refusal","timestamp":"2026-09-10T12:01:00Z","plane":"pre-push","level":"warn","rules":["git.push_to_protected"]}"#,
            // Outside window (after 2026-09-10).
            r#"{"event":"refusal","timestamp":"2026-09-11T00:00:00Z","plane":"git-guard","level":"block","rules":["git.push_to_protected"]}"#,
        ],
    );

    write_gate_runs(repo.path(), home.path());

    let text = stdout_ok(&run_checks(
        repo.path(),
        home.path(),
        &["--since", "2026-09-10", "--until", "2026-09-10"],
    ));
    assert!(text.contains("Total stops in window: 6"), "{text}");
    assert!(text.contains("git.push_to_protected"), "{text}");
    assert!(text.contains("edit.protected_path"), "{text}");
    assert!(text.contains("git.commit_format"), "{text}");
    assert!(text.contains("not known"), "{text}");
    // Most frequent first in text output.
    let pos_push = text.find("git.push_to_protected").unwrap();
    let pos_edit = text.find("edit.protected_path").unwrap();
    let pos_fmt = text.find("git.commit_format").unwrap();
    assert!(pos_push < pos_edit && pos_edit < pos_fmt, "{text}");

    let raw_json = stdout_ok(&run_checks(
        repo.path(),
        home.path(),
        &["--since", "2026-09-10", "--until", "2026-09-10", "--json"],
    ));
    let doc: Value = serde_json::from_str(&raw_json).expect("valid JSON");
    assert_matches_schema(&doc);

    assert_eq!(doc["schema"], "checks/v1");
    assert_eq!(doc["schema_version"], 1);
    assert_eq!(doc["window"]["mode"], "dates");
    assert_eq!(doc["window"]["until"], "2026-09-10T23:59:59Z");
    assert_eq!(doc["refusals"]["status"], "counted");
    assert_eq!(doc["refusals"]["total_stops"], 6);
    assert_eq!(doc["refusals"]["broken_lines"], 0);
    assert_eq!(doc["refusals"]["by_where"]["guard"], 4);
    assert_eq!(doc["refusals"]["by_where"]["hook"], 2);

    let rules = doc["refusals"]["rules"].as_array().unwrap();
    assert_eq!(rules.len(), 3);
    assert_eq!(rules[0]["rule"], "git.push_to_protected");
    assert_eq!(rules[0]["stops"], 3);
    assert_eq!(rules[0]["repeats_within_10m"], 2);
    assert_eq!(rules[0]["where"], serde_json::json!(["hook", "guard"]));
    assert_eq!(rules[0]["harm"], "not known");
    assert_eq!(rules[0]["last_real_find"], "not known");
    assert_eq!(rules[0]["stop_right"], "not known");

    assert_eq!(rules[1]["rule"], "edit.protected_path");
    assert_eq!(rules[1]["stops"], 2);
    assert_eq!(rules[1]["repeats_within_10m"], 0);
    assert_eq!(rules[1]["where"], serde_json::json!(["guard"]));

    assert_eq!(rules[2]["rule"], "git.commit_format");
    assert_eq!(rules[2]["stops"], 1);
    assert_eq!(rules[2]["repeats_within_10m"], 0);
    assert_eq!(rules[2]["where"], serde_json::json!(["hook"]));

    assert_eq!(doc["test_runs"]["runs"], 4);
    assert_eq!(doc["test_runs"]["failures"], 2);
    assert_eq!(doc["test_runs"]["duration_ms"], 19_700);
    assert_eq!(doc["not_known"]["harm"], "not known");
    assert_eq!(doc["not_known"]["last_real_find"], "not known");
    assert_eq!(doc["not_known"]["stop_right"], "not known");
}

#[test]
fn special_case_empty_log_is_said_in_words() {
    let (repo, home) = init_repo();
    let text = stdout_ok(&run_checks(
        repo.path(),
        home.path(),
        &["--since", "2026-09-10"],
    ));
    assert!(
        text.to_lowercase()
            .contains("no entries in the refusals log"),
        "{text}"
    );
    assert!(text.contains("Total stops in window: not known"), "{text}");

    let raw = stdout_ok(&run_checks(
        repo.path(),
        home.path(),
        &["--since", "2026-09-10", "--json"],
    ));
    let doc: Value = serde_json::from_str(&raw).unwrap();
    assert_matches_schema(&doc);
    assert_eq!(doc["window"]["until"], Value::Null);
    assert_eq!(doc["refusals"]["status"], "empty");
    assert_eq!(doc["refusals"]["recording_since"], "not known");
    assert_eq!(doc["refusals"]["total_stops"], "not known");
    assert_eq!(doc["refusals"]["by_where"], "not known");
    assert_eq!(doc["refusals"]["by_plane"], "not known");
    assert_eq!(doc["refusals"]["rules"], "not known");
    assert!(!doc["refusals"]["notes"].as_array().unwrap().is_empty());
}

#[test]
fn special_case_no_test_runs_reports_not_known_in_json() {
    let (repo, home) = init_repo();
    write_refusals(
        repo.path(),
        &[r#"{"event":"refusal_recording_started","timestamp":"2026-09-01T00:00:00Z"}"#],
    );

    let text = stdout_ok(&run_checks(
        repo.path(),
        home.path(),
        &["--since", "2026-09-10", "--until", "2026-09-15"],
    ));
    assert!(
        text.contains("Recorded runs in window: not known"),
        "{text}"
    );

    let raw = stdout_ok(&run_checks(
        repo.path(),
        home.path(),
        &["--since", "2026-09-10", "--until", "2026-09-15", "--json"],
    ));
    let doc: Value = serde_json::from_str(&raw).unwrap();
    assert_matches_schema(&doc);
    assert_eq!(doc["test_runs"]["runs"], "not known");
    assert_eq!(doc["test_runs"]["failures"], "not known");
    assert_eq!(doc["test_runs"]["duration_ms"], "not known");
    assert_eq!(doc["test_runs"]["by_mode"], "not known");
    assert_eq!(doc["test_runs"]["unreadable_records"], 0);
}

#[test]
fn special_case_recording_started_after_window_reports_not_known_stops() {
    let (repo, home) = init_repo();
    write_refusals(
        repo.path(),
        &[
            r#"{"event":"refusal_recording_started","timestamp":"2026-09-20T00:00:00Z"}"#,
            r#"{"event":"refusal","timestamp":"2026-09-20T09:00:00Z","plane":"pre-push","level":"block","rules":["git.branch_naming"]}"#,
        ],
    );

    let raw = stdout_ok(&run_checks(
        repo.path(),
        home.path(),
        &["--since", "2026-09-10", "--until", "2026-09-15", "--json"],
    ));
    let doc: Value = serde_json::from_str(&raw).unwrap();
    assert_matches_schema(&doc);
    assert_eq!(doc["refusals"]["status"], "after_window");
    assert_eq!(doc["refusals"]["recording_since"], "2026-09-20T00:00:00Z");
    assert_eq!(doc["refusals"]["total_stops"], "not known");
    assert_eq!(doc["refusals"]["by_where"], "not known");
    assert_eq!(doc["refusals"]["by_plane"], "not known");
    assert_eq!(doc["refusals"]["rules"], "not known");
}

#[test]
fn special_case_zero_stops_after_recording_started_reports_zero() {
    let (repo, home) = init_repo();
    write_refusals(
        repo.path(),
        &[r#"{"event":"refusal_recording_started","timestamp":"2026-09-01T00:00:00Z"}"#],
    );

    let raw = stdout_ok(&run_checks(
        repo.path(),
        home.path(),
        &["--since", "2026-09-10", "--until", "2026-09-15", "--json"],
    ));
    let doc: Value = serde_json::from_str(&raw).unwrap();
    assert_matches_schema(&doc);
    assert_eq!(doc["refusals"]["status"], "counted");
    assert_eq!(doc["refusals"]["recording_since"], "2026-09-01T00:00:00Z");
    assert_eq!(doc["refusals"]["total_stops"], 0);
    assert_eq!(doc["refusals"]["by_where"], serde_json::json!({}));
    assert_eq!(doc["refusals"]["by_plane"], serde_json::json!({}));
    assert_eq!(doc["refusals"]["rules"], serde_json::json!([]));
}

#[test]
fn special_case_log_started_inside_window_is_said_in_words() {
    let (repo, home) = init_repo();
    write_refusals(
        repo.path(),
        &[
            r#"{"event":"refusal_recording_started","timestamp":"2026-09-12T08:30:00Z"}"#,
            r#"{"event":"refusal","timestamp":"2026-09-12T09:00:00Z","plane":"pre-push","level":"block","rules":["git.branch_naming"]}"#,
        ],
    );

    let text = stdout_ok(&run_checks(
        repo.path(),
        home.path(),
        &["--since", "2026-09-10", "--until", "2026-09-15"],
    ));
    assert!(
        text.contains("recording began at 2026-09-12T08:30:00Z, inside the window"),
        "{text}"
    );

    let raw = stdout_ok(&run_checks(
        repo.path(),
        home.path(),
        &["--since", "2026-09-10", "--until", "2026-09-15", "--json"],
    ));
    let doc: Value = serde_json::from_str(&raw).unwrap();
    assert_matches_schema(&doc);
    assert_eq!(doc["refusals"]["status"], "partial");
    assert_eq!(doc["refusals"]["recording_since"], "2026-09-12T08:30:00Z");
    assert_eq!(doc["refusals"]["total_stops"], 1);
}

#[test]
fn special_case_broken_line_is_said_in_words_without_leaking_content() {
    let (repo, home) = init_repo();
    write_refusals(
        repo.path(),
        &[
            r#"{"event":"refusal_recording_started","timestamp":"2026-09-01T00:00:00Z"}"#,
            "NOT JSON /secret/private/path.sh SUPER_SECRET_COMMAND_TEXT",
            r#"{"event":"refusal","timestamp":"2026-09-10T10:00:00Z","plane":"git-guard","level":"block","rules":["git.push_to_protected"],"command":"git push --force /secret/repo","path":"/private/key.pem","message":"SECRET_LOG_MESSAGE"}"#,
            r#"{"event":"refusal","timestamp":"not-a-timestamp","plane":"git-guard","level":"block","rules":["git.push_to_protected"]}"#,
        ],
    );
    let local_gate = repo.path().join("target/codeflow-gate");
    let in_window_secs = codeflow_core::coord::parse_time("2026-09-10T12:00:00Z").unwrap();
    write_run_json(
        &local_gate,
        "broken-run",
        "BROKEN_JSON_WITH_SECRET_RUN_TEXT /secret/run/path",
        in_window_secs,
    );

    let out = run_checks(
        repo.path(),
        home.path(),
        &["--since", "2026-09-10", "--until", "2026-09-10"],
    );
    let text = stdout_ok(&out);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(text.contains("2 broken lines"), "{text}");
    assert!(text.contains("Total stops in window: 1"), "{text}");
    assert!(text.contains("1 unreadable test run record"), "{text}");

    let raw_out = run_checks(
        repo.path(),
        home.path(),
        &["--since", "2026-09-10", "--until", "2026-09-10", "--json"],
    );
    let raw = stdout_ok(&raw_out);
    let raw_stderr = String::from_utf8_lossy(&raw_out.stderr);
    let doc: Value = serde_json::from_str(&raw).unwrap();
    assert_matches_schema(&doc);
    assert_eq!(doc["refusals"]["total_stops"], 1);
    assert_eq!(doc["refusals"]["broken_lines"], 2);
    assert_eq!(doc["test_runs"]["runs"], "not known");
    assert_eq!(doc["test_runs"]["failures"], "not known");
    assert_eq!(doc["test_runs"]["duration_ms"], "not known");
    assert_eq!(doc["test_runs"]["by_mode"], "not known");
    assert_eq!(doc["test_runs"]["unreadable_records"], 1);

    for secret in [
        "/secret/private/path.sh",
        "SUPER_SECRET_COMMAND_TEXT",
        "git push --force",
        "/secret/repo",
        "/private/key.pem",
        "SECRET_LOG_MESSAGE",
        "BROKEN_JSON_WITH_SECRET_RUN_TEXT",
        "/secret/run/path",
        "refusals.jsonl",
    ] {
        assert!(!text.contains(secret), "leaked {secret} in text:\n{text}");
        assert!(
            !stderr.contains(secret),
            "leaked {secret} in stderr:\n{stderr}"
        );
        assert!(!raw.contains(secret), "leaked {secret} in json:\n{raw}");
        assert!(
            !raw_stderr.contains(secret),
            "leaked {secret} in json stderr:\n{raw_stderr}"
        );
    }
}

#[test]
fn same_refusal_count_as_ceremony_report_for_the_same_window() {
    let (repo, home) = init_repo();
    write_refusals(
        repo.path(),
        &[
            r#"{"event":"refusal_recording_started","timestamp":"2026-09-01T00:00:00Z"}"#,
            r#"{"event":"refusal","timestamp":"2026-09-09T23:59:59Z","plane":"pre-push","level":"block","rules":["git.branch_naming"]}"#,
            r#"{"event":"refusal","timestamp":"2026-09-10T09:00:00Z","plane":"git-guard","level":"block","rules":["git.commit_to_protected","git.branch_naming"]}"#,
            r#"{"event":"refusal","timestamp":"2026-09-10T10:00:00Z","plane":"pre-push","level":"block","rules":["git.push_to_protected"]}"#,
            r#"{"event":"refusal","timestamp":"2026-09-10T10:05:00Z","plane":"pre-push","level":"warn","rules":["git.push_to_protected"]}"#,
            r#"{"event":"refusal","timestamp":"2026-09-10T11:00:00Z","plane":"edit-guard","level":"block","rules":["edit.protected_path"]}"#,
            r#"{"event":"refusal","timestamp":"2026-09-11T00:00:00Z","plane":"git-guard","level":"block","rules":["git.commit_to_protected"]}"#,
        ],
    );

    let ceremony = stdout_ok(&run_ceremony(
        repo.path(),
        home.path(),
        &["--since", "2026-09-10", "--until", "2026-09-10"],
    ));
    let checks_raw = stdout_ok(&run_checks(
        repo.path(),
        home.path(),
        &["--since", "2026-09-10", "--until", "2026-09-10", "--json"],
    ));
    let doc: Value = serde_json::from_str(&checks_raw).unwrap();
    assert_matches_schema(&doc);

    assert!(
        ceremony.contains(
            "Refusals hit by this clone's hooks and guards: 3 (edit-guard 1, git-guard 1, pre-push 1)"
        ),
        "{ceremony}"
    );
    assert_eq!(doc["refusals"]["total_stops"], 3);
    assert_eq!(doc["refusals"]["by_plane"]["edit-guard"], 1);
    assert_eq!(doc["refusals"]["by_plane"]["git-guard"], 1);
    assert_eq!(doc["refusals"]["by_plane"]["pre-push"], 1);
}

#[test]
fn large_log_of_10000_entries_reads_within_ten_seconds() {
    let (repo, home) = init_repo();
    let dir = repo.path().join(".git/codeflow/ledger/refusals");
    std::fs::create_dir_all(&dir).unwrap();
    let base = codeflow_core::coord::parse_time("2026-09-10T00:00:00Z").unwrap();
    let mut buf = String::with_capacity(10_000 * 120);
    buf.push_str(r#"{"event":"refusal_recording_started","timestamp":"2026-09-01T00:00:00Z"}"#);
    buf.push('\n');
    for i in 0..10_000u64 {
        let ts = rfc3339_from_unix(base + i * 3);
        let (plane, rule) = match i % 3 {
            0 => ("git-guard", "git.commit_to_protected"),
            1 => ("pre-push", "git.push_to_protected"),
            _ => ("edit-guard", "edit.protected_path"),
        };
        writeln!(
            buf,
            r#"{{"event":"refusal","timestamp":"{ts}","plane":"{plane}","level":"block","rules":["{rule}"]}}"#
        )
        .unwrap();
    }
    std::fs::write(dir.join("refusals.jsonl"), &buf).unwrap();

    let started = Instant::now();
    let raw = stdout_ok(&run_checks(
        repo.path(),
        home.path(),
        &["--since", "2026-09-01", "--json"],
    ));
    let elapsed = started.elapsed();
    let doc: Value = serde_json::from_str(&raw).unwrap();
    assert_matches_schema(&doc);
    assert_eq!(doc["refusals"]["total_stops"], 10_000);
    assert!(
        elapsed < Duration::from_secs(10),
        "reading 10,000 entries took {elapsed:?} (must be < 10s)"
    );
}

#[test]
fn default_window_is_last_14_days_and_read_only() {
    let (repo, home) = init_repo();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let two_days_ago = rfc3339_from_unix(now.saturating_sub(2 * 86_400));
    let thirty_days_ago = rfc3339_from_unix(now.saturating_sub(30 * 86_400));
    let sixty_days_ago = rfc3339_from_unix(now.saturating_sub(60 * 86_400));

    let lines = [
        format!(r#"{{"event":"refusal_recording_started","timestamp":"{sixty_days_ago}"}}"#),
        format!(
            r#"{{"event":"refusal","timestamp":"{thirty_days_ago}","plane":"git-guard","level":"block","rules":["git.commit_to_protected"]}}"#
        ),
        format!(
            r#"{{"event":"refusal","timestamp":"{two_days_ago}","plane":"pre-push","level":"block","rules":["git.push_to_protected"]}}"#
        ),
    ];
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    write_refusals(repo.path(), &refs);

    let ledger_path = repo
        .path()
        .join(".git/codeflow/ledger/refusals/refusals.jsonl");
    let before = std::fs::read(&ledger_path).unwrap();

    let raw = stdout_ok(&run_checks(repo.path(), home.path(), &["--json"]));
    let doc: Value = serde_json::from_str(&raw).unwrap();
    assert_matches_schema(&doc);
    assert_eq!(doc["window"]["mode"], "last_14_days");
    assert_eq!(doc["window"]["until"], Value::Null);
    assert_eq!(doc["refusals"]["total_stops"], 1);
    assert_eq!(doc["refusals"]["rules"][0]["rule"], "git.push_to_protected");

    let after = std::fs::read(&ledger_path).unwrap();
    assert_eq!(before, after, "report checks must be read-only");
}

/// TSK-1845 fault 1: a hidden character in a rule or a plane stays a JSON
/// value; `--json` prints valid JSON that keeps the exact text.
#[test]
fn json_stays_valid_json_when_a_rule_or_plane_holds_a_hidden_character() {
    let (repo, home) = init_repo();
    write_refusals(
        repo.path(),
        &[
            r#"{"event":"refusal_recording_started","timestamp":"2026-09-01T00:00:00Z"}"#,
            r#"{"event":"refusal","timestamp":"2026-09-10T10:00:00Z","plane":"pre-\u0085push","level":"block","rules":["git.\u200bpush\u202e"]}"#,
        ],
    );
    let raw = stdout_ok(&run_checks(
        repo.path(),
        home.path(),
        &["--since", "2026-09-10", "--until", "2026-09-10", "--json"],
    ));
    let doc: Value =
        serde_json::from_str(&raw).unwrap_or_else(|error| panic!("not JSON ({error}):\n{raw}"));
    assert_matches_schema(&doc);
    assert_eq!(
        doc["refusals"]["rules"][0]["rule"],
        "git.\u{200b}push\u{202e}"
    );
    assert_eq!(doc["refusals"]["by_plane"]["pre-\u{85}push"], 1);
    // The terminal never receives the hidden characters themselves.
    for hidden in ['\u{85}', '\u{200b}', '\u{202e}'] {
        assert!(!raw.contains(hidden), "raw {hidden:?} in:\n{raw}");
    }
}

/// TSK-1845 fault 2: a valid block refusal whose rules are damaged counts
/// as a stop under "rule not named", in both reports, and is no broken line.
#[test]
fn a_refusal_with_damaged_rules_counts_under_rule_not_named() {
    let (repo, home) = init_repo();
    write_refusals(
        repo.path(),
        &[
            r#"{"event":"refusal_recording_started","timestamp":"2026-09-01T00:00:00Z"}"#,
            r#"{"event":"refusal","timestamp":"2026-09-10T10:00:00Z","plane":"pre-push","level":"block","rules":"git.push_to_protected"}"#,
            r#"{"event":"refusal","timestamp":"2026-09-10T10:01:00Z","plane":"git-guard","level":"block","rules":[7]}"#,
            r#"{"event":"refusal","timestamp":"2026-09-10T11:00:00Z","plane":"git-guard","level":"block","rules":["git.commit_to_protected"]}"#,
        ],
    );
    let window = ["--since", "2026-09-10", "--until", "2026-09-10"];
    let raw = stdout_ok(&run_checks(
        repo.path(),
        home.path(),
        &[&window[..], &["--json"][..]].concat(),
    ));
    let doc: Value = serde_json::from_str(&raw).unwrap();
    assert_matches_schema(&doc);
    assert_eq!(doc["refusals"]["total_stops"], 3);
    assert_eq!(doc["refusals"]["broken_lines"], 0);
    let rules = doc["refusals"]["rules"].as_array().unwrap();
    assert_eq!(rules[0]["rule"], "rule not named");
    assert_eq!(rules[0]["stops"], 2);
    assert_eq!(rules[0]["repeats_within_10m"], 1);
    assert_eq!(rules[0]["where"], serde_json::json!(["hook", "guard"]));
    assert_eq!(rules[1]["rule"], "git.commit_to_protected");

    let text = stdout_ok(&run_checks(repo.path(), home.path(), &window));
    assert!(text.contains("rule not named"), "{text}");

    let ceremony = stdout_ok(&run_ceremony(repo.path(), home.path(), &window));
    assert!(
        ceremony
            .contains("Refusals hit by this clone's hooks and guards: 3 (git-guard 2, pre-push 1)"),
        "{ceremony}"
    );
}

/// TSK-1845 fault 5: an impossible calendar date is refused, naming it; a
/// wrong start never becomes 1970 and a wrong end never removes the limit.
#[test]
fn an_impossible_date_is_refused_by_name() {
    let (repo, home) = init_repo();
    for args in [
        &["--since", "2026-02-30"][..],
        &["--since", "2026-02-29"][..],
        &["--since", "2026-01-01", "--until", "2026-04-31"][..],
        &["--since", "2026-01-01", "--until", "2026-13-01"][..],
        &["--since", "1960-01-01"][..],
    ] {
        let wrong = args[args.len() - 1];
        let out = run_checks(repo.path(), home.path(), args);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {stderr}");
        assert!(stderr.contains(wrong), "{args:?}: {stderr}");
        assert!(out.stdout.is_empty(), "{args:?}");
    }
    stdout_ok(&run_checks(
        repo.path(),
        home.path(),
        &["--since", "2028-02-29"],
    ));
}

/// TSK-1845 fault 6: one line that is not valid UTF-8 is one broken line;
/// the rest of the ledger is still read.
#[test]
fn a_line_of_broken_utf8_leaves_the_rest_of_the_ledger_readable() {
    let (repo, home) = init_repo();
    let dir = repo.path().join(".git/codeflow/ledger/refusals");
    std::fs::create_dir_all(&dir).unwrap();
    let mut bytes =
        br#"{"event":"refusal_recording_started","timestamp":"2026-09-01T00:00:00Z"}"#.to_vec();
    bytes.extend_from_slice(b"\n\xff\xfe broken\n");
    bytes.extend_from_slice(
        br#"{"event":"refusal","timestamp":"2026-09-10T10:00:00Z","plane":"pre-push","level":"block","rules":["git.push_to_protected"]}"#,
    );
    bytes.push(b'\n');
    std::fs::write(dir.join("refusals.jsonl"), bytes).unwrap();

    let raw = stdout_ok(&run_checks(
        repo.path(),
        home.path(),
        &["--since", "2026-09-10", "--until", "2026-09-10", "--json"],
    ));
    let doc: Value = serde_json::from_str(&raw).unwrap();
    assert_matches_schema(&doc);
    assert_eq!(doc["refusals"]["status"], "counted");
    assert_eq!(doc["refusals"]["total_stops"], 1);
    assert_eq!(doc["refusals"]["broken_lines"], 1);
}

/// TSK-1845 fault 6: a pipe in the refusals folder is refused at once: the
/// report says the log could not be read and never waits.
#[test]
fn a_pipe_in_the_refusals_folder_is_refused_without_waiting() {
    let (repo, home) = init_repo();
    write_refusals(
        repo.path(),
        &[r#"{"event":"refusal_recording_started","timestamp":"2026-09-01T00:00:00Z"}"#],
    );
    let fifo = repo
        .path()
        .join(".git/codeflow/ledger/refusals/refusals-ses-pipe.jsonl");
    assert!(Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .unwrap()
        .success());
    // Nobody opens the write end of this FIFO, so a reader that opens it
    // waits forever; sixty seconds proves refusal without waiting instead of
    // hanging the test.
    let empty_path = tempfile::tempdir().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_codeflow"))
        .args(["report", "checks", "--since", "2026-09-10", "--json"])
        .current_dir(repo.path())
        .env("PATH", empty_path.path())
        .env("CODEFLOW_HOME", home.path())
        .env("CARGO_TARGET_DIR", repo.path().join("target"))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = drain_pipe::drain_pipe(child.stdout.take());
    let stderr = drain_pipe::drain_pipe(child.stderr.take());
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if started.elapsed() > Duration::from_secs(60) {
            child.kill().unwrap();
            let _ = child.wait();
            panic!("report checks waited on a pipe in the refusals folder");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let raw = stdout_ok(&Output {
        status,
        stdout: stdout.join().unwrap(),
        stderr: stderr.join().unwrap(),
    });
    let doc: Value = serde_json::from_str(&raw).unwrap();
    assert_matches_schema(&doc);
    assert_eq!(doc["refusals"]["status"], "unreadable");
}

/// TSK-1845 fault 2: without the marker that recording began, no other
/// event stands in for it in `report checks`: the counts are a floor and
/// the start is not known. `report ceremony` keeps its earlier reading and
/// counts the same ledger as in 4.3.1.
#[test]
fn a_ledger_without_the_marker_never_claims_full_coverage() {
    let (repo, home) = init_repo();
    write_refusals(
        repo.path(),
        &[
            r#"{"event":"other","timestamp":"2026-08-01T00:00:00Z"}"#,
            r#"{"event":"refusal","timestamp":"2026-08-02T00:00:00Z","plane":"pre-push","level":"warn","rules":["git.push_to_protected"]}"#,
            r#"{"event":"refusal","timestamp":"2026-09-10T10:00:00Z","plane":"pre-push","level":"block","rules":["git.push_to_protected"]}"#,
            r#"{"event":"refusal","timestamp":"2026-09-10T11:00:00Z","plane":"git-guard","level":"block","rules":["git.commit_to_protected"]}"#,
        ],
    );
    let window = ["--since", "2026-09-10", "--until", "2026-09-10"];
    let raw = stdout_ok(&run_checks(
        repo.path(),
        home.path(),
        &[&window[..], &["--json"][..]].concat(),
    ));
    let doc: Value = serde_json::from_str(&raw).unwrap();
    assert_matches_schema(&doc);
    assert_eq!(doc["refusals"]["status"], "partial");
    assert_eq!(doc["refusals"]["recording_since"], "not known");
    assert_eq!(doc["refusals"]["total_stops"], 2);
    let notes = doc["refusals"]["notes"].to_string();
    assert!(notes.contains("start is not known"), "{notes}");

    let ceremony = stdout_ok(&run_ceremony(repo.path(), home.path(), &window));
    assert!(
        ceremony
            .contains("Refusals hit by this clone's hooks and guards: 2 (git-guard 1, pre-push 1)"),
        "{ceremony}"
    );
    assert!(!ceremony.contains("recorded none"), "{ceremony}");
}

fn run_record(run_id: &str, started_at: Option<&str>, outcomes: &str) -> String {
    let started = started_at.map_or(String::new(), |at| format!(r#""started_at":"{at}","#));
    format!(
        r#"{{"schema_version":2,"run_id":"{run_id}",{started}"mode":"quick","passed":true,"outcomes":{outcomes}}}"#
    )
}

/// TSK-1845 fault 4: the day of a run is the start time the run recorded;
/// the file time, which a copy changes, is never used. A run without a
/// valid start time, a broken one or one in the future, is counted apart
/// as day not known.
#[test]
fn the_day_of_a_run_is_its_recorded_start_never_the_file_time() {
    let (repo, home) = init_repo();
    let gate = repo.path().join("target/codeflow-gate");
    let in_window = codeflow_core::coord::parse_time("2026-09-10T12:00:00Z").unwrap();
    let outside = codeflow_core::coord::parse_time("2026-10-20T12:00:00Z").unwrap();
    let one = r#"[{"name":"t","state":"passed","duration_ms":1000}]"#;
    // Started in the window, file copied (written) on a later day: counted.
    write_run_json(
        &gate,
        "copied",
        &run_record("copied", Some("2026-09-10T08:00:00Z"), one),
        outside,
    );
    // File written in the window, started on another day: not counted.
    write_run_json(
        &gate,
        "other-day",
        &run_record("other-day", Some("2026-09-01T08:00:00Z"), one),
        in_window,
    );
    // Day not known: no start, a broken start, a start in the future.
    for (id, started) in [
        ("none", None),
        ("broken", Some("2026-09-10 08:00")),
        ("future", Some("9999-01-01T00:00:00Z")),
    ] {
        write_run_json(&gate, id, &run_record(id, started, one), in_window);
    }
    let raw = stdout_ok(&run_checks(
        repo.path(),
        home.path(),
        &["--since", "2026-09-10", "--until", "2026-09-10", "--json"],
    ));
    let doc: Value = serde_json::from_str(&raw).unwrap();
    assert_matches_schema(&doc);
    assert_eq!(doc["test_runs"]["runs"], 1);
    assert_eq!(doc["test_runs"]["duration_ms"], 1000);
    assert_eq!(doc["test_runs"]["day_not_known"], 3);
    assert_eq!(doc["test_runs"]["unreadable_records"], 0);
    let notes = doc["test_runs"]["notes"].to_string();
    assert!(
        notes.contains("3 recorded test runs hold no start time"),
        "{notes}"
    );
}

/// TSK-1845 fault 3: a run with a verdict but no target durations makes
/// its time not known, never 0 ms, in the total and in its mode.
#[test]
fn a_run_without_durations_makes_the_time_not_known() {
    let (repo, home) = init_repo();
    let gate = repo.path().join("target/codeflow-gate");
    let at = codeflow_core::coord::parse_time("2026-09-10T12:00:00Z").unwrap();
    let started = Some("2026-09-10T08:00:00Z");
    write_run_json(
        &gate,
        "timed",
        &run_record(
            "timed",
            started,
            r#"[{"name":"t","state":"passed","duration_ms":1000}]"#,
        ),
        at,
    );
    write_run_json(&gate, "empty", &run_record("empty", started, "[]"), at);
    write_run_json(
        &gate,
        "missing",
        &run_record("missing", started, r#"[{"name":"t","state":"passed"}]"#),
        at,
    );
    let window = ["--since", "2026-09-10", "--until", "2026-09-10"];
    let raw = stdout_ok(&run_checks(
        repo.path(),
        home.path(),
        &[&window[..], &["--json"][..]].concat(),
    ));
    let doc: Value = serde_json::from_str(&raw).unwrap();
    assert_matches_schema(&doc);
    assert_eq!(doc["test_runs"]["runs"], 3);
    assert_eq!(doc["test_runs"]["failures"], 0);
    assert_eq!(doc["test_runs"]["duration_ms"], "not known");
    assert_eq!(doc["test_runs"]["by_mode"][0]["mode"], "quick");
    assert_eq!(doc["test_runs"]["by_mode"][0]["duration_ms"], "not known");
    let text = stdout_ok(&run_checks(repo.path(), home.path(), &window));
    assert!(
        text.contains("Recorded runs in window: 3 (failed 0, total target time not known)"),
        "{text}"
    );
}
