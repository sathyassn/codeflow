//! Exercise the surface report against real Git status, without a configured gate.

use serde_json::Value;
use std::path::Path;
use std::process::Command;

#[path = "support/process_folders.rs"]
mod process_folders;

fn git(root: &Path, args: &[&str]) {
    assert!(codeflow_core::git::judging_command()
        .current_dir(root)
        .args(args)
        .status()
        .unwrap()
        .success());
}

fn invoke(root: &Path, args: &[&str], exit: i32) -> std::process::Output {
    let output = Command::new(env!("CARGO_BIN_EXE_codeflow"))
        .current_dir(root)
        .env("CODEFLOW_HOME", process_folders::isolated_home())
        .arg("test")
        .args(args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(exit), "{output:?}");
    output
}

fn report(root: &Path, args: &[&str], exit: i32) -> Value {
    let output = invoke(root, &[&["surface"][..], args].concat(), exit);
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn clean_and_unmatched_changes_have_distinct_counts() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    assert_eq!(report(root, &[], 0)["scanned_paths"], 0);
    std::fs::write(root.join("other.rs"), "").unwrap();
    let unmatched = report(root, &[], 0);
    assert_eq!(unmatched["scanned_paths"], 1);
    assert_eq!(unmatched["findings"], serde_json::json!([]));
}

#[test]
fn surface_accepts_leading_strict_and_rejects_gate_options() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    std::fs::write(root.join("api.rs"), "").unwrap();
    let strict = invoke(root, &["--strict", "surface"], 1);
    assert_eq!(
        serde_json::from_slice::<Value>(&strict.stdout).unwrap()["mode"],
        "strict"
    );
    for args in [
        &["--lock-status", "surface"][..],
        &["--config", "missing.json", "surface"],
        &["--wait-seconds", "1", "surface"],
        &["--mode", "quick", "surface"],
        &["--since", "HEAD", "surface"],
        &["--all", "surface"],
        &["--only", "target", "surface"],
    ] {
        let output = invoke(root, args, 2);
        assert!(String::from_utf8_lossy(&output.stderr).contains("gate options do not apply"));
    }
}

#[test]
fn shadow_reports_each_gap_and_strict_requires_matching_tests() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    assert_eq!(
        report(root, &["--strict"], 0)["findings"],
        serde_json::json!([])
    );
    std::fs::create_dir(root.join("tests")).unwrap();
    std::fs::write(root.join("auth.rs"), "changed").unwrap();
    git(root, &["add", "auth.rs"]);
    std::fs::write(root.join("tests/api_unit.rs"), "").unwrap();
    std::fs::write(root.join("tests/auth_unit.rs"), "").unwrap();
    let shadow = report(root, &[], 0);
    assert_eq!(shadow["mode"], "shadow");
    let findings = shadow["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0]["surface"], "auth/policy");
    assert_eq!(
        findings[0]["missing"],
        serde_json::json!(["integration", "adversarial"])
    );
    assert_eq!(
        report(root, &["--strict"], 1)["findings"],
        shadow["findings"]
    );
    for name in ["auth_contract.rs", "auth_probe.rs"] {
        std::fs::write(root.join("tests").join(name), "").unwrap();
    }
    let strict = report(root, &["--strict"], 0);
    assert_eq!(strict["mode"], "strict");
    assert_eq!(strict["findings"][0]["missing"], serde_json::json!([]));
    git(root, &["add", "tests/auth_probe.rs"]);
    std::fs::remove_file(root.join("tests/auth_probe.rs")).unwrap();
    assert_eq!(
        report(root, &["--strict"], 1)["findings"][0]["missing"],
        serde_json::json!(["adversarial"])
    );
}

#[test]
fn invalid_repository_is_an_error_even_in_shadow_mode() {
    let dir = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_codeflow"))
        .current_dir(dir.path())
        .env("CODEFLOW_HOME", process_folders::isolated_home())
        .args(["test", "surface"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("git status"));
}
