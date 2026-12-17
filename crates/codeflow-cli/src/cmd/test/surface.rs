//! Offline hints from changed path names. No test execution or gate credit.

use codeflow_core::git;
use serde_json::json;
use std::collections::BTreeSet;
use std::path::Path;

const SURFACES: &[(&str, &[&str])] = &[
    (
        "API/contracts",
        &["api", "contract", "contracts", "endpoint", "routes"],
    ),
    (
        "persistence/state",
        &["db", "database", "persistence", "state", "storage", "store"],
    ),
    (
        "auth/policy",
        &[
            "auth",
            "authentication",
            "authorization",
            "policy",
            "permissions",
        ],
    ),
    ("CLI/flags", &["cli", "cmd", "flag", "flags", "args"]),
    (
        "config/migrations",
        &[
            "config",
            "configuration",
            "migration",
            "migrations",
            "settings",
        ],
    ),
    (
        "UI/flows",
        &["ui", "component", "components", "flow", "flows", "views"],
    ),
];

const CLASSES: &[(&str, &[&str])] = &[
    ("unit", &["unit"]),
    ("integration", &["integration", "contract", "e2e"]),
    (
        "adversarial",
        &["adversarial", "probe", "probes", "negative"],
    ),
];

#[derive(Default)]
struct Evidence<'a> {
    changed: BTreeSet<&'a str>,
    tests: BTreeSet<(&'static str, &'a str)>,
}

fn findings(status: &str) -> Vec<serde_json::Value> {
    let mut evidence: Vec<_> = SURFACES.iter().map(|_| Evidence::default()).collect();
    for record in status.split('\0').filter(|record| !record.is_empty()) {
        // Porcelain v1 with renames disabled has one XY pair and one path.
        let (xy, path) = record.split_at(3);
        let lower = path.to_ascii_lowercase();
        let extension = Path::new(&lower).extension();
        if extension.is_some_and(|ext| ext == "md" || ext == "rst") {
            continue;
        }
        let words: Vec<_> = lower.split(|c: char| !c.is_ascii_alphanumeric()).collect();
        let matches = |names: &[&str]| names.iter().any(|name| words.contains(name));
        // Rust modules under src can implement a command named "test".
        let rust = extension.is_some_and(|ext| ext == "rs");
        let in_source = rust && lower.split('/').any(|part| part == "src");
        let cargo_test = rust && lower.split('/').any(|part| part == "tests") && !in_source;
        let test = matches(&["tests", "spec", "specs", "probe", "probes"])
            || (!in_source && matches(&["test"]))
            || lower.ends_with("_test.rs");
        let mut classes: Vec<_> = CLASSES
            .iter()
            .filter(|(_, aliases)| matches(aliases))
            .map(|&(class, _)| class)
            .collect();
        if cargo_test && classes.is_empty() {
            classes.push("integration");
        }
        for ((_, names), item) in SURFACES.iter().zip(&mut evidence) {
            if !matches(names) {
                continue;
            }
            if !test {
                item.changed.insert(path);
            } else if !xy.contains('D') {
                item.tests
                    .extend(classes.iter().map(|&class| (class, path)));
            }
        }
    }

    evidence
        .into_iter()
        .zip(SURFACES)
        .filter(|(item, _)| !item.changed.is_empty())
        .map(|(item, (surface, _))| {
            let missing: Vec<_> = CLASSES
                .iter()
                .map(|&(name, _)| name)
                .filter(|name| !item.tests.iter().any(|(class, _)| class == name))
                .collect();
            json!({
                "surface": surface,
                "changed": item.changed,
                "tests": item.tests,
                "missing": missing,
            })
        })
        .collect()
}

pub(super) fn run(root: &Path, strict: bool) -> i32 {
    let result = git::local_objects_only(&mut git::judging_command())
        .current_dir(root)
        .args([
            "--no-optional-locks",
            "status",
            "--porcelain=v1",
            "-z",
            "--no-renames",
            "--untracked-files=all",
        ])
        .output();
    let Ok(output) = result else {
        eprintln!("codeflow test surface: cannot start git status");
        return 2;
    };
    if !output.status.success() {
        eprintln!("codeflow test surface: git status failed, check the working tree");
        return 2;
    }
    let Ok(status) = std::str::from_utf8(&output.stdout) else {
        eprintln!("codeflow test surface: git status returned a non-UTF-8 path");
        return 2;
    };
    let findings = findings(status);
    let uncovered = findings.iter().any(|item| item["missing"] != json!([]));
    let mode = if strict { "strict" } else { "shadow" };
    println!("{}", json!({"mode": mode, "findings": findings}));
    i32::from(strict && uncovered)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rust_command_modules_and_integration_tests_have_distinct_roles() {
        let report = findings(" M cli/src/cmd/test/surface.rs\0?? cli/tests/test_surface.rs\0");
        assert_eq!(report[0]["changed"], json!(["cli/src/cmd/test/surface.rs"]));
        assert_eq!(report[0]["missing"], json!(["unit", "adversarial"]));
    }

    #[test]
    fn unrelated_classes_and_deleted_tests_cannot_cover_a_change() {
        let report = findings(" M cli/src/cmd/test.rs\0 D tests/cli_unit.rs\0?? tests/api_unit.rs\0?? tests/cli_e2e.rs\0");
        assert_eq!(report[0]["missing"], json!(["unit", "adversarial"]));
        assert_eq!(
            report[0]["tests"],
            json!([["integration", "tests/cli_e2e.rs"]])
        );
    }

    #[test]
    fn all_surfaces_include_deletions_and_paths_with_spaces() {
        let report = findings(" D api/v1.rs\0 M state/db.sql\0?? policy.json\0A  flags.rs\0?? migrations/01.sql\0 M ui/new flow.tsx\0?? docs/api.md\0");
        assert_eq!(report.len(), 6);
        for (item, (surface, _)) in report.iter().zip(SURFACES) {
            assert_eq!(item["surface"], *surface);
            assert_eq!(item["changed"].as_array().unwrap().len(), 1);
            assert_eq!(
                item["missing"],
                json!(["unit", "integration", "adversarial"])
            );
        }
    }
}
