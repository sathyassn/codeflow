//! Exercise the receipt checker outside a repository.

use std::process::Command;

use serde_json::Value;

fn check_modes(input: Option<&str>, expected_fields: &[&str]) {
    let dir = tempfile::tempdir().unwrap();
    if let Some(input) = input {
        std::fs::write(dir.path().join("receipt.json"), input).unwrap();
    }
    for mode in ["shadow", "strict"] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_codeflow"));
        command
            .current_dir(dir.path())
            .env("CODEFLOW_HOME", dir.path().join("home"))
            .args(["review", "receipt-check", "receipt.json"]);
        if mode == "strict" {
            command.arg("--strict");
        }
        let output = command.output().unwrap();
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
    }
}

#[test]
fn documented_receipt_and_changes_are_valid() {
    let example = include_str!("../../../docs/cli.md")
        .split_once("#### Review verdict receipts")
        .unwrap()
        .1
        .split_once("```json\n")
        .unwrap()
        .1
        .split_once("```")
        .unwrap()
        .0;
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

#[test]
fn file_and_json_errors_are_structured_in_both_modes() {
    for input in [None, Some("{"), Some("[]")] {
        check_modes(input, &["$"]);
    }
}
