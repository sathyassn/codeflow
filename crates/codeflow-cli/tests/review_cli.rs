//! Exercise the receipt checker outside a repository.

use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;

/// The revisions the example receipt in `docs/cli.md` names.
const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";
const BASE: &str = "fedcba9876543210fedcba9876543210fedcba98";
const EXPECTED: [&str; 4] = ["--head", HEAD, "--base", BASE];

fn example() -> &'static str {
    include_str!("../../../docs/cli.md")
        .split_once("#### Review verdict receipts")
        .unwrap()
        .1
        .split_once("```json\n")
        .unwrap()
        .1
        .split_once("```")
        .unwrap()
        .0
}

fn run(dir: &Path, revision: &[&str], mode: &str) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_codeflow"));
    command
        .current_dir(dir)
        .env("CODEFLOW_HOME", dir.join("home"))
        .args(["review", "receipt-check", "receipt.json"])
        .args(revision);
    if mode == "strict" {
        command.arg("--strict");
    }
    command.output().unwrap()
}

/// Run both modes in `dir` and return the findings, the same in both.
fn check_dir(dir: &Path, revision: &[&str], expected_fields: &[&str]) -> Value {
    let [shadow, strict] = ["shadow", "strict"].map(|mode| {
        let output = run(dir, revision, mode);
        let valid = expected_fields.is_empty();
        assert_eq!(
            output.status.code(),
            Some(i32::from(mode == "strict" && !valid)),
            "{output:?}"
        );
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["mode"], mode);
        assert_eq!(report["valid"], valid);
        let fields: Vec<_> = report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["field"].as_str().unwrap())
            .collect();
        assert_eq!(fields, expected_fields);
        report["findings"].clone()
    });
    assert_eq!(shadow, strict);
    strict
}

fn check_revision(input: Option<&str>, revision: &[&str], expected_fields: &[&str]) -> Value {
    let dir = tempfile::tempdir().unwrap();
    if let Some(input) = input {
        std::fs::write(dir.path().join("receipt.json"), input).unwrap();
    }
    check_dir(dir.path(), revision, expected_fields)
}

fn check_modes(input: Option<&str>, expected_fields: &[&str]) -> Value {
    check_revision(input, &EXPECTED, expected_fields)
}

#[test]
fn documented_receipt_and_changes_are_valid() {
    let example = example();
    check_modes(Some(example), &[]);
    let mut receipt: Value = serde_json::from_str(example).unwrap();
    receipt["severity_counts"]["high"] = 1.into();
    check_modes(Some(&receipt.to_string()), &["verdict"]);
    receipt["verdict"] = "CHANGES".into();
    check_modes(Some(&receipt.to_string()), &[]);
    receipt.as_object_mut().unwrap().remove("not_verified");
    receipt["head_sha"] = "short".into();
    check_modes(Some(&receipt.to_string()), &["head_sha", "not_verified"]);
}

/// The report of `input` in one mode, against the example's revision.
fn report(input: &str, mode: &str) -> Value {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("receipt.json"), input).unwrap();
    serde_json::from_slice(&run(dir.path(), &EXPECTED, mode).stdout).unwrap()
}

#[test]
fn the_report_tells_a_recorded_rejection_from_an_approval() {
    let mut receipt: Value = serde_json::from_str(example()).unwrap();
    for mode in ["shadow", "strict"] {
        for verdict in ["APPROVE", "CHANGES"] {
            receipt["verdict"] = verdict.into();
            let report = report(&receipt.to_string(), mode);
            assert_eq!(report["valid"], true, "{report}");
            assert_eq!(report["verdict"], verdict, "{report}");
            assert_eq!(report["scope"]["head_sha"], HEAD);
            assert_eq!(report["scope"]["base_sha"], BASE);
            assert_eq!(report["scope"]["not_verified"], receipt["not_verified"]);
        }
    }
    // What the receipt says stays readable when it is not valid, and an
    // unknown verdict is never printed as one.
    receipt["head_sha"] = "1".repeat(40).into();
    let stale = report(&receipt.to_string(), "strict");
    assert_eq!(stale["valid"], false);
    assert_eq!(stale["verdict"], "CHANGES");
    assert_eq!(stale["scope"]["head_sha"], "1".repeat(40));
    receipt["verdict"] = "approve".into();
    receipt["not_verified"] = serde_json::json!([]);
    let unknown = report(&receipt.to_string(), "strict");
    assert!(unknown["verdict"].is_null(), "{unknown}");
    assert!(unknown["scope"]["not_verified"].is_null(), "{unknown}");
    assert!(report("{", "shadow")["verdict"].is_null());
}

#[test]
fn file_and_json_errors_are_structured_in_both_modes() {
    let cut = &example()[..example().len() / 2];
    for input in [None, Some(""), Some("{"), Some("[]"), Some(cut)] {
        check_modes(input, &["$"]);
    }
    // A folder is there and cannot be read as a file.
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("receipt.json")).unwrap();
    check_dir(dir.path(), &EXPECTED, &["$"]);
}

#[test]
fn a_receipt_for_another_revision_is_a_mismatch_in_both_modes() {
    let other = "1".repeat(40);
    for (head, base, fields) in [
        (other.as_str(), BASE, &["head_sha"][..]),
        (HEAD, other.as_str(), &["base_sha"]),
        // The two revisions swapped.
        (BASE, HEAD, &["head_sha", "base_sha"]),
    ] {
        let findings = check_revision(Some(example()), &["--head", head, "--base", base], fields);
        let message = findings[0]["message"].as_str().unwrap();
        assert!(message.contains("another revision"), "{message}");
    }
    // Letter case does not change the commit a SHA names.
    let (head, base) = (HEAD.to_uppercase(), BASE.to_uppercase());
    check_revision(Some(example()), &["--head", &head, "--base", &base], &[]);
}

#[test]
fn a_receipt_is_never_reported_as_checked_without_a_revision() {
    let findings = check_revision(Some(example()), &[], &["$"]);
    let message = findings[0]["message"].as_str().unwrap();
    assert!(message.contains("revision not compared"), "{message}");
}

#[test]
fn an_incomplete_expected_revision_is_a_usage_error_in_both_modes() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("receipt.json"), example()).unwrap();
    let digits = "40 hexadecimal digits";
    for (revision, named) in [
        (&["--head", HEAD][..], "--base"),
        (&["--base", BASE], "--head"),
        (&["--head", &HEAD[..12], "--base", BASE], digits),
        (&["--head", HEAD, "--base", ""], digits),
        (&["--head", "HEAD", "--base", "main"], digits),
    ] {
        for mode in ["shadow", "strict"] {
            let output = run(dir.path(), revision, mode);
            assert_eq!(output.status.code(), Some(2), "{revision:?} {output:?}");
            assert!(output.stdout.is_empty(), "{output:?}");
            let said = String::from_utf8_lossy(&output.stderr);
            assert!(said.contains(named), "{revision:?}: {said}");
        }
    }
}

#[test]
fn a_receipt_that_names_two_heads_never_matches() {
    let second = format!("\"head_sha\": \"{}\",\n  \"head_sha\"", "f".repeat(40));
    let repeated = example().replacen("\"head_sha\"", &second, 1);
    let findings = check_modes(Some(&repeated), &["$"]);
    let message = findings[0]["message"].as_str().unwrap();
    assert!(message.contains("repeated field"), "{message}");

    let mut listed: Value = serde_json::from_str(example()).unwrap();
    listed["head_sha"] = serde_json::json!([HEAD, "f".repeat(40)]);
    check_modes(Some(&listed.to_string()), &["head_sha"]);
}
