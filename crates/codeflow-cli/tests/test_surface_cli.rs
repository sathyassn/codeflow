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

fn commit_all(root: &Path, message: &str) {
    git(root, &["add", "."]);
    git(
        root,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-q",
            "-m",
            message,
        ],
    );
}

fn write_file(root: &Path, relative: &str, content: &str) {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, content).unwrap();
}

fn seed_configured_repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    let config = serde_json::json!({
        "schema_version": "1.0",
        "execution": {
            "run_everything": ["Cargo.toml"]
        },
        "targets": [
            {
                "name": "build-tool",
                "runner": "custom",
                "narrow": ["tools/**"],
                "modes": {
                    "essential": {"command": "touch ran-marker && exit 99"},
                    "full": {"command": "touch ran-marker && exit 99"}
                }
            },
            {
                "name": "code-tests",
                "runner": "custom",
                "narrow": ["src/**", "tests/**"],
                "requires": ["shared-lint"],
                "modes": {
                    "quick": {"command": "touch ran-marker && exit 99"},
                    "full": {"command": "touch ran-marker && exit 99"}
                }
            },
            {
                "name": "scaffold-tests",
                "runner": "custom",
                "narrow": ["assets/**"],
                "requires": ["shared-lint"],
                "modes": {"full": {"command": "touch ran-marker && exit 99"}}
            },
            {
                "name": "docs-tests",
                "runner": "custom",
                "narrow": ["docs/**"],
                "requires": ["build-tool", "shared-lint"],
                "modes": {
                    "essential": {"command": "touch ran-marker && exit 99"},
                    "full": {"command": "touch ran-marker && exit 99"}
                }
            },
            {
                "name": "shared-lint",
                "runner": "custom",
                "narrow": ["src/**", "assets/**", "docs/**"],
                "modes": {
                    "quick": {"command": "touch ran-marker && exit 99"},
                    "essential": {"command": "touch ran-marker && exit 99"},
                    "full": {"command": "touch ran-marker && exit 99"}
                }
            },
            {
                "name": "disabled-check",
                "enabled": false,
                "runner": "custom",
                "narrow": ["src/**", "assets/**", "docs/**"],
                "modes": {"full": {"command": "touch ran-marker && exit 99"}}
            }
        ]
    });
    write_file(
        root,
        ".codeflow/test-config.json",
        &serde_json::to_string_pretty(&config).unwrap(),
    );
    write_file(root, "docs/old.md", "existing doc\n");
    commit_all(root, "chore: seed test config");
    dir
}

fn target_names(report: &Value) -> Vec<&str> {
    report["configured_targets"]
        .as_array()
        .expect("configured_targets array")
        .iter()
        .map(|entry| entry["name"].as_str().unwrap())
        .collect()
}

#[test]
fn configured_targets_cover_code_scaffold_docs_and_mixed_diffs_offline() {
    // 1. Code diff
    let code_repo = seed_configured_repo();
    write_file(code_repo.path(), "src/api/routes.rs", "pub fn route() {}\n");
    let code_shadow = report(code_repo.path(), &[], 0);
    assert_eq!(code_shadow["scanned_paths"], 1);
    assert_eq!(
        code_shadow["affected_paths"],
        serde_json::json!(["src/api/routes.rs"])
    );
    assert_eq!(target_names(&code_shadow), ["code-tests", "shared-lint"]);
    assert_eq!(code_shadow["unmapped_paths"], serde_json::json!([]));
    let code_strict = report(code_repo.path(), &["--strict"], 1);
    assert_eq!(
        code_strict["configured_targets"],
        code_shadow["configured_targets"]
    );
    assert!(!code_repo.path().join("ran-marker").exists());

    // 2. Scaffold diff
    let scaffold_repo = seed_configured_repo();
    write_file(
        scaffold_repo.path(),
        "assets/scaffold/templates/readme.md",
        "# template\n",
    );
    let scaffold_shadow = report(scaffold_repo.path(), &[], 0);
    assert_eq!(scaffold_shadow["scanned_paths"], 1);
    assert_eq!(
        scaffold_shadow["affected_paths"],
        serde_json::json!(["assets/scaffold/templates/readme.md"])
    );
    assert_eq!(
        target_names(&scaffold_shadow),
        ["scaffold-tests", "shared-lint"]
    );
    assert_eq!(scaffold_shadow["unmapped_paths"], serde_json::json!([]));
    assert_eq!(
        report(scaffold_repo.path(), &["--strict"], 0)["configured_targets"],
        scaffold_shadow["configured_targets"]
    );

    // 3. Documentation diff (includes transitive prerequisite build-tool)
    let docs_repo = seed_configured_repo();
    write_file(docs_repo.path(), "docs/api.md", "# API\n");
    let docs_shadow = report(docs_repo.path(), &[], 0);
    assert_eq!(docs_shadow["scanned_paths"], 1);
    assert_eq!(
        docs_shadow["affected_paths"],
        serde_json::json!(["docs/api.md"])
    );
    assert_eq!(
        target_names(&docs_shadow),
        ["build-tool", "docs-tests", "shared-lint"]
    );
    assert_eq!(docs_shadow["unmapped_paths"], serde_json::json!([]));
    assert_eq!(
        report(docs_repo.path(), &["--strict"], 0)["configured_targets"],
        docs_shadow["configured_targets"]
    );

    // 4. Mixed diff: names all affected paths, deduplicates shared targets, stable across runs
    let mixed_repo = seed_configured_repo();
    write_file(
        mixed_repo.path(),
        "src/api/routes.rs",
        "pub fn route() {}\n",
    );
    write_file(
        mixed_repo.path(),
        "assets/scaffold/templates/readme.md",
        "# template\n",
    );
    write_file(mixed_repo.path(), "docs/api.md", "# API\n");
    let first = report(mixed_repo.path(), &[], 0);
    let second = report(mixed_repo.path(), &[], 0);
    assert_eq!(first, second, "repeated runs must be byte-stable");
    assert_eq!(first["scanned_paths"], 3);
    assert_eq!(
        first["affected_paths"],
        serde_json::json!([
            "assets/scaffold/templates/readme.md",
            "docs/api.md",
            "src/api/routes.rs"
        ])
    );
    assert_eq!(
        target_names(&first),
        [
            "build-tool",
            "code-tests",
            "docs-tests",
            "scaffold-tests",
            "shared-lint"
        ]
    );
    let shared = first["configured_targets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["name"] == "shared-lint")
        .unwrap();
    assert_eq!(
        shared["matched_paths"],
        serde_json::json!([
            "assets/scaffold/templates/readme.md",
            "docs/api.md",
            "src/api/routes.rs"
        ])
    );
    assert!(!mixed_repo.path().join("ran-marker").exists());
}

#[test]
fn renamed_unmapped_and_invalid_config_boundaries_are_explicit() {
    // Renamed file maps both old and new paths
    let rename_repo = seed_configured_repo();
    std::fs::create_dir_all(rename_repo.path().join("assets/scaffold")).unwrap();
    git(
        rename_repo.path(),
        &["mv", "docs/old.md", "assets/scaffold/moved.md"],
    );
    let renamed = report(rename_repo.path(), &[], 0);
    assert_eq!(
        renamed["affected_paths"],
        serde_json::json!(["assets/scaffold/moved.md", "docs/old.md"])
    );
    assert_eq!(
        target_names(&renamed),
        ["build-tool", "docs-tests", "scaffold-tests", "shared-lint"]
    );

    // Unmapped path reports the same gap in shadow and strict, blocking only strict
    let unmapped_repo = seed_configured_repo();
    write_file(unmapped_repo.path(), "misc/orphan.txt", "unmapped\n");
    let unmapped_shadow = report(unmapped_repo.path(), &[], 0);
    assert_eq!(unmapped_shadow["configured_targets"], serde_json::json!([]));
    assert_eq!(
        unmapped_shadow["unmapped_paths"],
        serde_json::json!(["misc/orphan.txt"])
    );
    let unmapped_strict = report(unmapped_repo.path(), &["--strict"], 1);
    assert_eq!(
        unmapped_strict["unmapped_paths"],
        unmapped_shadow["unmapped_paths"]
    );

    // run_everything selects all enabled targets once
    let shared_repo = seed_configured_repo();
    write_file(shared_repo.path(), "Cargo.toml", "[package]\n");
    let shared_report = report(shared_repo.path(), &[], 0);
    assert_eq!(
        target_names(&shared_report),
        [
            "build-tool",
            "code-tests",
            "docs-tests",
            "scaffold-tests",
            "shared-lint"
        ]
    );

    // Malformed test-config.json fails with exit 2 in both modes
    let broken_repo = seed_configured_repo();
    write_file(
        broken_repo.path(),
        ".codeflow/test-config.json",
        "{not json",
    );
    let broken_shadow = invoke(broken_repo.path(), &["surface"], 2);
    assert!(
        String::from_utf8_lossy(&broken_shadow.stderr).contains("test config"),
        "{:?}",
        String::from_utf8_lossy(&broken_shadow.stderr)
    );
    invoke(broken_repo.path(), &["surface", "--strict"], 2);
}
