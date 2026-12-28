//! End-to-end tests for `codeflow report checks` (TSK-1845).
#![cfg(unix)]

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

    let in_window_secs = codeflow_core::coord::parse_time("2026-09-10T12:00:00Z").unwrap();
    let old_secs = codeflow_core::coord::parse_time("2026-09-01T12:00:00Z").unwrap();

    let local_gate = repo.path().join("target/codeflow-gate");
    let durable_gate = codeflow_core::board::export::gate_runs_dir(repo.path(), home.path());

    // Quick run (passed, 1200ms) in target/codeflow-gate.
    write_run_json(
        &local_gate,
        "run-quick-1",
        r#"{"schema_version":2,"run_id":"run-quick-1","mode":"quick","passed":true,"outcomes":[{"name":"rust-quick","state":"passed","duration_ms":1200}]}"#,
        in_window_secs,
    );
    // Essential run (failed, 3500ms) in target/codeflow-gate.
    write_run_json(
        &local_gate,
        "run-ess-1",
        r#"{"schema_version":2,"run_id":"run-ess-1","mode":"essential","passed":false,"outcomes":[{"name":"rust-a","state":"passed","duration_ms":2000},{"name":"rust-b","state":"failed","duration_ms":1500}]}"#,
        in_window_secs + 60,
    );
    // Full run present in BOTH target/codeflow-gate and home gate-runs: counted ONCE (10_000ms).
    let full_json = r#"{"schema_version":2,"run_id":"run-full-dup","mode":"full","passed":true,"outcomes":[{"name":"rust-full","state":"passed","duration_ms":10000}]}"#;
    write_run_json(&local_gate, "run-full-dup", full_json, in_window_secs + 120);
    write_run_json(&durable_gate, "run-full-dup", full_json, in_window_secs + 120);
    // Durable-only full run (failed, 5000ms) in home gate-runs.
    write_run_json(
        &durable_gate,
        "run-full-home",
        r#"{"schema_version":2,"run_id":"run-full-home","mode":"full","passed":false,"outcomes":[{"name":"rust-full","state":"failed","duration_ms":5000}]}"#,
        in_window_secs + 180,
    );
    // Old run before window: excluded.
    write_run_json(
        &durable_gate,
        "run-old",
        r#"{"schema_version":2,"run_id":"run-old","mode":"full","passed":true,"outcomes":[{"name":"rust-full","state":"passed","duration_ms":99999}]}"#,
        old_secs,
    );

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
        text.to_lowercase().contains("no entries in the refusals log"),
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
    assert!(text.contains("Recorded runs in window: not known"), "{text}");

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
            r#"NOT JSON /secret/private/path.sh SUPER_SECRET_COMMAND_TEXT"#,
            r#"{"event":"refusal","timestamp":"2026-09-10T10:00:00Z","plane":"git-guard","level":"block","rules":["git.push_to_protected"],"command":"git push --force /secret/repo","path":"/private/key.pem","message":"SECRET_LOG_MESSAGE"}"#,
            r#"{"event":"refusal","timestamp":"not-a-timestamp","plane":"git-guard","level":"block","rules":["git.push_to_protected"]}"#,
        ],
    );
    let local_gate = repo.path().join("target/codeflow-gate");
    let in_window_secs = codeflow_core::coord::parse_time("2026-09-10T12:00:00Z").unwrap();
    write_run_json(
        &local_gate,
        "broken-run",
        r#"BROKEN_JSON_WITH_SECRET_RUN_TEXT /secret/run/path"#,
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
fn large_log_of_10000_entries_reads_in_under_a_second() {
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
        buf.push_str(&format!(
            r#"{{"event":"refusal","timestamp":"{ts}","plane":"{plane}","level":"block","rules":["{rule}"]}}"#
        ));
        buf.push('\n');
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
        elapsed < Duration::from_secs(1),
        "reading 10,000 entries took {elapsed:?} (must be < 1s)"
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

    let ledger_path = repo.path().join(".git/codeflow/ledger/refusals/refusals.jsonl");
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
