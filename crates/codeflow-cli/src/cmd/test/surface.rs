//! Offline hints from changed path names. No test execution or gate credit.

use codeflow_core::git;
use serde_json::json;
use std::collections::BTreeSet;
use std::path::Path;

const SURFACES: &[(&str, &[&str])] = &[
    (
        "API/contracts",
        &[
            "api",
            "apis",
            "contract",
            "contracts",
            "endpoint",
            "route",
            "routes",
        ],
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
            "policies",
            "permission",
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

fn default_test_class(path: &str) -> Option<&'static str> {
    const CODE_EXTENSIONS: &[&str] = &[
        "rs", "py", "go", "js", "jsx", "ts", "tsx", "mjs", "cjs", "mts", "cts", "java", "kt",
        "scala", "rb", "php", "cs", "swift", "c", "cc", "cpp", "sh", "bash", "exs", "dart",
    ];
    let (dirs, file) = path.rsplit_once('/').unwrap_or(("", path));
    let (stem, ext) = file.rsplit_once('.')?;
    if !CODE_EXTENSIONS.contains(&ext) {
        return None;
    }
    let has_dir = |name| dirs.split('/').any(|part| part == name);
    // Rust command modules can live in src/cmd/test/.
    let rust_source = ext == "rs" && has_dir("src");
    if ext == "rs" && has_dir("tests") && !rust_source {
        return Some("integration");
    }
    let named = file == "tests.rs"
        || stem.starts_with("test_")
        || stem.ends_with("_test")
        || matches!(stem.rsplit_once('.'), Some((_, "test" | "spec")))
        || stem.ends_with("_probe");
    (named || has_dir("__tests__") || has_dir("tests") || (has_dir("test") && !rust_source))
        .then_some("unit")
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
        let test = default_test_class(&lower);
        if test.is_some()
            && lower
                .split('/')
                .any(|part| matches!(part, "fixtures" | "helpers" | "testdata" | "mocks"))
        {
            continue;
        }
        let mut classes: Vec<_> = CLASSES
            .iter()
            .filter(|(_, aliases)| matches(aliases))
            .map(|&(class, _)| class)
            .collect();
        if classes.is_empty() {
            classes.extend(test);
        }
        for ((_, names), item) in SURFACES.iter().zip(&mut evidence) {
            if !matches(names) {
                continue;
            }
            if test.is_none() {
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
    // With --no-renames, Git emits one NUL per changed path.
    let scanned_paths = status.matches('\0').count();
    let findings = findings(status);
    let uncovered = findings.iter().any(|item| item["missing"] != json!([]));
    let mode = if strict { "strict" } else { "shadow" };
    println!(
        "{}",
        json!({"mode": mode, "scanned_paths": scanned_paths, "findings": findings})
    );
    i32::from(strict && uncovered)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn product_paths_with_test_words_remain_visible() {
        let report = findings(" M api/spec.yaml\0 M config/test.yaml\0 M .codeflow/test-config.json\0 M src/auth/probe.rs\0");
        assert_eq!(report.len(), 3);
        assert_eq!(report[0]["changed"], json!(["api/spec.yaml"]));
        assert_eq!(report[1]["changed"], json!(["src/auth/probe.rs"]));
        assert_eq!(report[1]["tests"], json!([]));
        assert_eq!(
            report[2]["changed"],
            json!([".codeflow/test-config.json", "config/test.yaml"])
        );
    }

    #[test]
    fn standard_unit_names_cover_their_surface() {
        for path in [
            "test_auth.py",
            "auth_test.go",
            "auth.test.ts",
            "auth.test.js",
            "auth.spec.ts",
            "src/auth/tests.rs",
            "tests/unit/auth.rs",
            "__tests__/auth.ts",
            "test/auth.py",
        ] {
            let report = findings(&format!(" M auth.rs\0?? {path}\0"));
            assert_eq!(report[0]["tests"], json!([["unit", path]]), "{path}");
        }
    }

    #[test]
    fn support_files_never_supply_evidence() {
        for dir in ["fixtures", "helpers", "testdata", "mocks"] {
            let report = findings(&format!(" M auth.rs\0?? tests/{dir}/auth_probe.rs\0"));
            assert_eq!(report[0]["tests"], json!([]), "{dir}");
        }
    }

    #[test]
    fn common_surface_aliases_match() {
        let report = findings(" M policies.rs\0 M permission.rs\0 M permissions.rs\0 M apis.rs\0 M route.rs\0 M routes.rs\0");
        assert_eq!(
            report[0]["changed"],
            json!(["apis.rs", "route.rs", "routes.rs"])
        );
        assert_eq!(
            report[1]["changed"],
            json!(["permission.rs", "permissions.rs", "policies.rs"])
        );
    }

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
