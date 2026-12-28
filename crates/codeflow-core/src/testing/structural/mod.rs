//! Structural integrity check — bidirectional source↔test mapping.
//!
//! For a given target with a `structural` block, this module:
//!
//! 1. **Source → Test (missing):** every file matching `source_glob` must map,
//!    via `pattern_map` regex rules, to an expected test path that exists on
//!    disk. Files covered by `exclusions.no_test_required` are skipped.
//! 2. **Test → Source (orphaned):** every file matching `test_glob` must have
//!    a matching source somewhere in `source_glob`. Test files covered by
//!    `exclusions.orphan_allowed` are skipped.
//!
//! The two directions are independent; a target may configure either or both.
//! When no `structural` block is declared, the target is skipped entirely.
//!
//! Glob semantics follow the `glob` crate — `**` matches any number of path
//! components; `*` matches within a single component. Patterns are evaluated
//! repo-relative (the project root is the working directory passed to
//! [`validate_target`]).

use std::path::{Path, PathBuf};

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::testing::config::{
    ExclusionEntry, PatternMapEntry, StructuralConfig, StructuralExclusions, TargetConfig,
};
use crate::testing::error::TestingError;

/// Outcome of a single target's structural check.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StructuralResult {
    /// Target name this result describes.
    pub target: String,
    /// Scanned source files.
    pub sources_scanned: usize,
    /// Scanned test files.
    pub tests_scanned: usize,
    /// Source files excluded via `no_test_required`.
    pub sources_excluded: usize,
    /// Test files excluded via `orphan_allowed`.
    pub tests_excluded: usize,
    /// Source files with no matching test — missing coverage.
    pub missing: Vec<MissingFinding>,
    /// Test files with no matching source — orphans.
    pub orphans: Vec<OrphanFinding>,
    /// True when both directions pass.
    pub pass: bool,
}

impl StructuralResult {
    /// Total number of findings (missing + orphans).
    #[must_use]
    pub fn finding_count(&self) -> usize {
        self.missing.len() + self.orphans.len()
    }
}

/// A source file that has no corresponding test.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MissingFinding {
    /// Source file path (repo-relative).
    pub source: String,
    /// Test path derived from `pattern_map` (if any rule matched).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_test: Option<String>,
}

/// A test file that doesn't map back to any source.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrphanFinding {
    /// Test file path (repo-relative).
    pub test: String,
}

/// Validate structural integrity for a single target.
///
/// Returns `Ok(None)` when the target has no `structural` block (the check is
/// not applicable). Returns `Ok(Some(result))` otherwise — callers inspect
/// `result.pass` to determine success.
///
/// # Errors
///
/// Returns `TestingError::ConfigInvalid` when a pattern in `pattern_map` or an
/// exclusion glob fails to compile. Filesystem walk errors bubble up as
/// `TestingError::Io`.
pub fn validate_target(
    target: &TargetConfig,
    project_dir: &Path,
) -> Result<Option<StructuralResult>, TestingError> {
    let Some(structural) = target.structural.as_ref() else {
        return Ok(None);
    };

    let plan = compile_plan(structural)?;
    let sources = gather_matches(project_dir, &structural.source_glob)?;
    let tests = gather_matches(project_dir, &structural.test_glob)?;

    let mut result = StructuralResult {
        target: target.name.clone(),
        sources_scanned: sources.len(),
        tests_scanned: tests.len(),
        sources_excluded: 0,
        tests_excluded: 0,
        missing: Vec::new(),
        orphans: Vec::new(),
        pass: true,
    };

    // Direction 1: source → test.
    for source in &sources {
        if plan.source_excluded(source) {
            result.sources_excluded += 1;
            continue;
        }
        let expected = plan.derive_test_path(source);
        let hit = expected
            .as_deref()
            .is_some_and(|rel| project_dir.join(rel).is_file());
        if !hit {
            result.missing.push(MissingFinding {
                source: source.clone(),
                expected_test: expected,
            });
        }
    }

    // Direction 2: test → source.
    for test in &tests {
        if plan.test_excluded(test) {
            result.tests_excluded += 1;
            continue;
        }
        if !plan.test_has_source(test, &sources) {
            result.orphans.push(OrphanFinding { test: test.clone() });
        }
    }

    result.pass = result.finding_count() == 0;
    Ok(Some(result))
}

/// Validate structural integrity for every target in the config that declares
/// one. Targets without `structural` are silently skipped.
///
/// # Errors
///
/// Propagates [`validate_target`] errors.
pub fn validate_all(
    targets: &[TargetConfig],
    project_dir: &Path,
) -> Result<Vec<StructuralResult>, TestingError> {
    let mut results = Vec::new();
    for target in targets {
        if !target.enabled {
            continue;
        }
        if let Some(result) = validate_target(target, project_dir)? {
            results.push(result);
        }
    }
    Ok(results)
}

// ---------------------------------------------------------------------------
// Compiled plan — precompiled regex + globs per target.
// ---------------------------------------------------------------------------

struct CompiledPattern {
    regex: Regex,
    template: String,
}

struct CompiledExclusion {
    pattern: glob::Pattern,
}

#[derive(Default)]
struct Plan {
    pattern_map: Vec<CompiledPattern>,
    source_excluded: Vec<CompiledExclusion>,
    test_excluded: Vec<CompiledExclusion>,
}

impl Plan {
    fn source_excluded(&self, source: &str) -> bool {
        self.source_excluded
            .iter()
            .any(|e| e.pattern.matches(source))
    }

    fn test_excluded(&self, test: &str) -> bool {
        self.test_excluded.iter().any(|e| e.pattern.matches(test))
    }

    /// Apply the first matching `pattern_map` entry to derive the expected
    /// test path. Returns `None` when no rule matches.
    fn derive_test_path(&self, source: &str) -> Option<String> {
        for entry in &self.pattern_map {
            if let Some(caps) = entry.regex.captures(source) {
                let mut out = String::with_capacity(entry.template.len());
                let template = entry.template.as_bytes();
                let mut i = 0;
                while i < template.len() {
                    let c = template[i];
                    if c == b'$' && i + 1 < template.len() {
                        let next = template[i + 1];
                        if next.is_ascii_digit() {
                            let idx = (next - b'0') as usize;
                            if let Some(m) = caps.get(idx) {
                                out.push_str(m.as_str());
                            }
                            i += 2;
                            continue;
                        }
                    }
                    out.push(c as char);
                    i += 1;
                }
                return Some(out);
            }
        }
        None
    }

    /// Reverse lookup — does the test path correspond to any known source?
    /// Applies `pattern_map` rules in reverse: for each candidate source, the
    /// derived test path must equal `test`.
    fn test_has_source(&self, test: &str, sources: &[String]) -> bool {
        for source in sources {
            if let Some(expected) = self.derive_test_path(source) {
                if expected == test {
                    return true;
                }
            }
        }
        false
    }
}

fn compile_plan(structural: &StructuralConfig) -> Result<Plan, TestingError> {
    let mut plan = Plan::default();

    for entry in &structural.pattern_map {
        let PatternMapEntry { source, test } = entry;
        let regex = Regex::new(source).map_err(|e| TestingError::ConfigInvalid {
            path: PathBuf::from("structural.pattern_map"),
            message: format!("invalid regex `{source}`: {e}"),
        })?;
        plan.pattern_map.push(CompiledPattern {
            regex,
            template: test.clone(),
        });
    }

    if let Some(StructuralExclusions {
        no_test_required,
        orphan_allowed,
    }) = structural.exclusions.as_ref()
    {
        plan.source_excluded = compile_exclusions(no_test_required, "no_test_required")?;
        plan.test_excluded = compile_exclusions(orphan_allowed, "orphan_allowed")?;
    }

    Ok(plan)
}

fn compile_exclusions(
    entries: &[ExclusionEntry],
    field: &str,
) -> Result<Vec<CompiledExclusion>, TestingError> {
    let mut out = Vec::with_capacity(entries.len());
    for e in entries {
        let pattern =
            glob::Pattern::new(&e.pattern).map_err(|err| TestingError::ConfigInvalid {
                path: PathBuf::from(format!("structural.exclusions.{field}")),
                message: format!("invalid glob `{}`: {err}", e.pattern),
            })?;
        out.push(CompiledExclusion { pattern });
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// File discovery — walk the repo and collect matches for a set of globs.
// ---------------------------------------------------------------------------

/// Collect every file path matching at least one of the supplied globs. Paths
/// are returned sorted and repo-relative.
///
/// Uses the `glob` crate with `MatchOptions` that honour leading `.` segments
/// so patterns like `.codeflow/**/*.sh` work correctly.
fn gather_matches(project_dir: &Path, patterns: &[String]) -> Result<Vec<String>, TestingError> {
    let mut collected: Vec<String> = Vec::new();
    let options = glob::MatchOptions {
        case_sensitive: true,
        require_literal_separator: true,
        require_literal_leading_dot: false,
    };

    for pattern in patterns {
        // The `glob` crate requires absolute patterns or patterns relative to
        // the current working directory. To keep results stable across CWDs,
        // we temporarily set CWD to project_dir via `chdir` — no, that's
        // racy. Instead, prefix the pattern with project_dir.
        // OS text rule (issue 79): the glob crate takes text, so a project
        // folder that is not valid UTF-8 is an error, not a lossy lookalike.
        let joined = project_dir.join(pattern);
        let absolute = joined
            .to_str()
            .ok_or_else(|| {
                TestingError::Io(std::io::Error::other(
                    "the project folder is not valid UTF-8, so structural globs cannot run",
                ))
            })?
            .to_string();
        let glob_iter =
            glob::glob_with(&absolute, options).map_err(|e| TestingError::ConfigInvalid {
                path: PathBuf::from("structural.source_glob/test_glob"),
                message: format!("invalid glob `{pattern}`: {e}"),
            })?;
        for entry in glob_iter {
            let path = match entry {
                Ok(p) => p,
                Err(e) => {
                    // Permission/IO errors during walk — surface as IO.
                    return Err(TestingError::Io(std::io::Error::other(e)));
                }
            };
            if !path.is_file() {
                continue;
            }
            if let Ok(rel) = path.strip_prefix(project_dir) {
                let rel_str = crate::portable_path::slashed(rel);
                collected.push(rel_str);
            }
        }
        refuse_names_that_are_not_text(project_dir, pattern)?;
    }

    collected.sort();
    collected.dedup();
    Ok(collected)
}

/// The `glob` crate's iterator skips a file whose name is not valid UTF-8
/// without a word, so a source or a test of that name would leave a passing
/// check unseen. Matching such a name needs bytes, which the crate does not
/// offer, so the check refuses (OS text rule, issue 79): the walk covers
/// everything under the pattern's literal folder, links followed as the
/// iterator follows them.
fn refuse_names_that_are_not_text(project_dir: &Path, pattern: &str) -> Result<(), TestingError> {
    // A literal file path names one file: no other name can match it.
    if !pattern.contains(['*', '?', '[']) {
        return Ok(());
    }
    let mut base = PathBuf::new();
    for part in pattern.split('/') {
        if part.contains(['*', '?', '[']) {
            break;
        }
        base.push(part);
    }
    let mut stack = vec![project_dir.join(&base)];
    let mut seen = std::collections::HashSet::new();
    while let Some(dir) = stack.pop() {
        let Ok(canonical) = dir.canonicalize() else {
            continue;
        };
        if !seen.insert(canonical) {
            continue;
        }
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(TestingError::Io(error)),
        };
        for entry in entries {
            let entry = entry.map_err(TestingError::Io)?;
            let path = entry.path();
            let name = crate::git::GitName::from_os_str(entry.file_name().as_os_str());
            if name.rule_text().is_err() {
                return Err(TestingError::Io(std::io::Error::other(format!(
                    "structural globs cannot run: the name `{}` under `{}` is not valid UTF-8",
                    name.display(),
                    crate::git::GitName::from_os_str(base.as_os_str()).display()
                ))));
            }
            if path.is_dir() {
                stack.push(path);
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Human-readable formatting
// ---------------------------------------------------------------------------

/// Render a structural result as a plain human-readable summary (zero escape bytes).
#[must_use]
pub fn format_human(result: &StructuralResult) -> String {
    format_human_styled(result, crate::terminal::Style::Plain).into_string()
}

/// Render a structural result with cf-ui signs, state words, and colours for `style`.
#[must_use]
pub fn format_human_styled(
    result: &StructuralResult,
    style: crate::terminal::Style,
) -> crate::terminal::StyledBlock {
    use crate::terminal::{Sign, StyledBlock};

    let pass_tok = Sign::Approved.with_word("Passed", style);
    let fail_tok = Sign::Failed.token(style);
    let mut out = StyledBlock::new();
    let _ = writeln!(out, "target: {}", result.target);
    let _ = writeln!(
        out,
        "  sources scanned: {} (excluded: {})",
        result.sources_scanned, result.sources_excluded
    );
    let _ = writeln!(
        out,
        "  tests scanned:   {} (excluded: {})",
        result.tests_scanned, result.tests_excluded
    );
    if result.missing.is_empty() {
        out.line(|line| {
            line.text("  direction 1 (source->test): ");
            line.token(&pass_tok);
        });
    } else {
        out.line(|line| {
            line.text("  direction 1 (source->test): ");
            line.token(&fail_tok);
            line.text(&format!(": {} missing", result.missing.len()));
        });
        for finding in &result.missing {
            let expected = finding.expected_test.as_deref().unwrap_or("<unmapped>");
            let _ = writeln!(out, "    MISSING: {} -> {}", finding.source, expected);
        }
    }
    if result.orphans.is_empty() {
        out.line(|line| {
            line.text("  direction 2 (test->source): ");
            line.token(&pass_tok);
        });
    } else {
        out.line(|line| {
            line.text("  direction 2 (test->source): ");
            line.token(&fail_tok);
            line.text(&format!(": {} orphaned", result.orphans.len()));
        });
        for finding in &result.orphans {
            let _ = writeln!(out, "    ORPHAN: {}", finding.test);
        }
    }
    out
}

/// Render multiple results as a single plain human block.
#[must_use]
pub fn format_human_all(results: &[StructuralResult]) -> String {
    format_human_all_styled(results, crate::terminal::Style::Plain).into_string()
}

/// Render multiple results with cf-ui signs, state words, and colours for `style`.
#[must_use]
pub fn format_human_all_styled(
    results: &[StructuralResult],
    style: crate::terminal::Style,
) -> crate::terminal::StyledBlock {
    use crate::terminal::StyledBlock;

    let mut out = StyledBlock::new();
    if results.is_empty() {
        let _ = writeln!(out, "no targets declare structural checks");
        return out;
    }
    let total_missing: usize = results.iter().map(|r| r.missing.len()).sum();
    let total_orphans: usize = results.iter().map(|r| r.orphans.len()).sum();
    for r in results {
        out.push_styled(&format_human_styled(r, style));
        let _ = writeln!(out);
    }
    let _ = writeln!(
        out,
        "summary: {} target(s), {} missing, {} orphan",
        results.len(),
        total_missing,
        total_orphans,
    );
    out
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::config::{
        ExclusionEntry, ModeCommand, PatternMapEntry, RunnerType, StructuralConfig,
        StructuralExclusions, TargetConfig,
    };
    use std::collections::BTreeMap;
    use std::fs;

    fn write(path: &Path, content: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, content).unwrap();
    }

    fn sample_target() -> TargetConfig {
        let mut modes = BTreeMap::new();
        modes.insert(
            "full".to_string(),
            ModeCommand {
                command: "true".to_string(),
            },
        );
        TargetConfig {
            name: "shell".to_string(),
            enabled: true,
            cwd: None,
            env: BTreeMap::new(),
            shell: crate::testing::config::CommandShell::Auto,
            requires: Vec::new(),
            outputs: Vec::new(),
            narrow: Vec::new(),
            input_class: None,
            evidence: None,
            exclusive: false,
            host_exclusive: false,
            heavy: None,
            workers: None,
            runner: RunnerType::Custom,
            modes,
            report: None,
            coverage: None,
            ci_skip: None,
            ci_skip_reason: None,
            timeout_seconds: None,
            stall_timeout_seconds: None,
            cleanup_grace_seconds: None,
            cleanup_records_seconds: None,
            cleanup_incomplete: None,
            structural: Some(StructuralConfig {
                source_glob: vec!["src/*.sh".to_string()],
                test_glob: vec!["tests/test-*.sh".to_string()],
                pattern_map: vec![PatternMapEntry {
                    source: r"^src/(.+)\.sh$".to_string(),
                    test: "tests/test-$1.sh".to_string(),
                }],
                exclusions: None,
            }),
            tags: Vec::new(),
            test_files: Vec::new(),
        }
    }

    /// Round eight on issue 79: the `glob` iterator skips a file whose name is
    /// not valid UTF-8, so the check refuses where such a file could hide a
    /// source or a test, even beneath a linked folder.
    #[cfg(unix)]
    #[test]
    fn a_file_that_is_not_utf8_stops_the_check_instead_of_hiding() {
        use std::os::unix::ffi::OsStrExt as _;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(&root.join("src/alpha.sh"), "# alpha");
        write(&root.join("tests/test-alpha.sh"), "# test");
        write(&root.join("elsewhere/real.txt"), "x");
        std::os::unix::fs::symlink("../elsewhere", root.join("src/link")).unwrap();
        assert!(
            validate_target(&sample_target(), root)
                .unwrap()
                .unwrap()
                .pass
        );
        // A pattern that is one literal file never needs a folder walk.
        let mut literal = sample_target();
        literal.structural.as_mut().unwrap().source_glob = vec!["src/alpha.sh".to_string()];
        assert!(validate_target(&literal, root).unwrap().unwrap().pass);
        let odd = root
            .join("elsewhere")
            .join(std::ffi::OsStr::from_bytes(b"caf\xe9.sh"));
        if fs::write(&odd, "# odd").is_err() {
            return; // this volume refuses names that are not UTF-8
        }
        let error = validate_target(&sample_target(), root).unwrap_err();
        assert!(error.to_string().contains("caf\\xe9.sh"), "{error}");
        assert!(error.to_string().contains("not valid UTF-8"), "{error}");
    }

    #[test]
    fn target_without_structural_block_returns_none() {
        let dir = tempfile::tempdir().unwrap();
        let mut target = sample_target();
        target.structural = None;
        let result = validate_target(&target, dir.path()).unwrap();
        assert!(result.is_none());
    }

    #[test]
    fn disabled_target_skipped_in_validate_all() {
        let dir = tempfile::tempdir().unwrap();
        let mut target = sample_target();
        target.enabled = false;
        let results = validate_all(std::slice::from_ref(&target), dir.path()).unwrap();
        assert!(results.is_empty());
    }

    #[test]
    fn pass_when_every_source_has_matching_test() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(&root.join("src/alpha.sh"), "# alpha");
        write(&root.join("src/beta.sh"), "# beta");
        write(&root.join("tests/test-alpha.sh"), "# test");
        write(&root.join("tests/test-beta.sh"), "# test");

        let target = sample_target();
        let result = validate_target(&target, root).unwrap().unwrap();
        assert!(result.pass);
        assert_eq!(result.sources_scanned, 2);
        assert_eq!(result.tests_scanned, 2);
        assert!(result.missing.is_empty());
        assert!(result.orphans.is_empty());
    }

    #[test]
    fn fail_when_source_has_no_test() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(&root.join("src/alpha.sh"), "# alpha");
        // deliberately no tests/test-alpha.sh

        let target = sample_target();
        let result = validate_target(&target, root).unwrap().unwrap();
        assert!(!result.pass);
        assert_eq!(result.missing.len(), 1);
        assert_eq!(result.missing[0].source, "src/alpha.sh");
        assert_eq!(
            result.missing[0].expected_test.as_deref(),
            Some("tests/test-alpha.sh")
        );
    }

    #[test]
    fn fail_when_test_has_no_source() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(&root.join("tests/test-ghost.sh"), "# orphan");

        let target = sample_target();
        let result = validate_target(&target, root).unwrap().unwrap();
        assert!(!result.pass);
        assert_eq!(result.orphans.len(), 1);
        assert_eq!(result.orphans[0].test, "tests/test-ghost.sh");
    }

    #[test]
    fn source_exclusion_skips_missing_test() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(&root.join("src/alpha.sh"), "# alpha");
        // no test file — would normally fail, but exclusion applies
        let mut target = sample_target();
        target.structural.as_mut().unwrap().exclusions = Some(StructuralExclusions {
            no_test_required: vec![ExclusionEntry {
                pattern: "src/*.sh".to_string(),
                reason: Some("smoke".to_string()),
            }],
            orphan_allowed: Vec::new(),
        });

        let result = validate_target(&target, root).unwrap().unwrap();
        assert!(result.pass);
        assert_eq!(result.sources_excluded, 1);
    }

    #[test]
    fn orphan_exclusion_allows_test_without_source() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(&root.join("tests/test-framework.sh"), "# framework");
        let mut target = sample_target();
        target.structural.as_mut().unwrap().exclusions = Some(StructuralExclusions {
            no_test_required: Vec::new(),
            orphan_allowed: vec![ExclusionEntry {
                pattern: "tests/test-framework.sh".to_string(),
                reason: None,
            }],
        });

        let result = validate_target(&target, root).unwrap().unwrap();
        assert!(result.pass);
        assert_eq!(result.tests_excluded, 1);
    }

    #[test]
    fn pattern_map_multiple_rules_first_match_wins() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(&root.join("src/alpha.py"), "# py");
        write(&root.join("tests/test_alpha.py"), "# py test");

        let mut target = sample_target();
        let s = target.structural.as_mut().unwrap();
        s.source_glob = vec!["src/*.py".to_string()];
        s.test_glob = vec!["tests/test_*.py".to_string()];
        s.pattern_map = vec![
            PatternMapEntry {
                source: r"^src/(.+)\.py$".to_string(),
                test: "tests/test_$1.py".to_string(),
            },
            PatternMapEntry {
                source: r"^src/(.+)\.py$".to_string(),
                test: "never/used.py".to_string(),
            },
        ];

        let result = validate_target(&target, root).unwrap().unwrap();
        assert!(result.pass);
    }

    #[test]
    fn invalid_regex_in_pattern_map_errors() {
        let dir = tempfile::tempdir().unwrap();
        let mut target = sample_target();
        target
            .structural
            .as_mut()
            .unwrap()
            .pattern_map
            .push(PatternMapEntry {
                source: "[unclosed".to_string(),
                test: "x".to_string(),
            });
        let err = validate_target(&target, dir.path()).unwrap_err();
        assert!(matches!(err, TestingError::ConfigInvalid { .. }));
    }

    #[test]
    fn invalid_glob_in_exclusion_errors() {
        let dir = tempfile::tempdir().unwrap();
        let mut target = sample_target();
        target.structural.as_mut().unwrap().exclusions = Some(StructuralExclusions {
            no_test_required: vec![ExclusionEntry {
                pattern: "[bad".to_string(),
                reason: None,
            }],
            orphan_allowed: Vec::new(),
        });
        let err = validate_target(&target, dir.path()).unwrap_err();
        assert!(matches!(err, TestingError::ConfigInvalid { .. }));
    }

    #[test]
    fn glob_edge_case_deep_nesting() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(&root.join("src/a/b/c/deep.sh"), "# deep");
        write(&root.join("tests/test-deep.sh"), "# test");

        let mut target = sample_target();
        let s = target.structural.as_mut().unwrap();
        s.source_glob = vec!["src/**/*.sh".to_string()];
        s.pattern_map = vec![PatternMapEntry {
            source: r"^src/.+/([^/]+)\.sh$".to_string(),
            test: "tests/test-$1.sh".to_string(),
        }];

        let result = validate_target(&target, root).unwrap().unwrap();
        assert!(result.pass, "deep-nested source should match — {result:?}");
    }

    #[test]
    fn derive_test_path_handles_literal_dollar_in_template() {
        let plan = Plan {
            pattern_map: vec![CompiledPattern {
                regex: Regex::new(r"^(.+)\.sh$").unwrap(),
                template: "$1.ok".to_string(),
            }],
            source_excluded: Vec::new(),
            test_excluded: Vec::new(),
        };
        assert_eq!(plan.derive_test_path("foo.sh"), Some("foo.ok".to_string()));
    }

    #[test]
    fn derive_test_path_no_match_returns_none() {
        let plan = Plan {
            pattern_map: vec![CompiledPattern {
                regex: Regex::new(r"^src/(.+)\.py$").unwrap(),
                template: "tests/$1.py".to_string(),
            }],
            source_excluded: Vec::new(),
            test_excluded: Vec::new(),
        };
        assert!(plan.derive_test_path("other/path.sh").is_none());
    }

    #[test]
    fn validate_all_aggregates_multiple_targets() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(&root.join("src/alpha.sh"), "# alpha");
        write(&root.join("tests/test-alpha.sh"), "# test");

        let target_a = sample_target();
        let mut target_b = sample_target();
        target_b.name = "other".to_string();
        target_b.structural = None; // skipped

        let results = validate_all(&[target_a, target_b], root).unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].target, "shell");
    }

    #[test]
    fn format_human_reports_findings() {
        let result = StructuralResult {
            target: "shell".to_string(),
            sources_scanned: 2,
            tests_scanned: 1,
            sources_excluded: 0,
            tests_excluded: 0,
            missing: vec![MissingFinding {
                source: "src/alpha.sh".to_string(),
                expected_test: Some("tests/test-alpha.sh".to_string()),
            }],
            orphans: vec![OrphanFinding {
                test: "tests/ghost.sh".to_string(),
            }],
            pass: false,
        };
        let out = format_human(&result);
        assert!(out.contains("MISSING: src/alpha.sh"));
        assert!(out.contains("ORPHAN: tests/ghost.sh"));
        assert!(out.contains("x Failed"));
    }

    #[test]
    fn format_human_all_reports_summary() {
        let result = StructuralResult {
            target: "shell".to_string(),
            sources_scanned: 0,
            tests_scanned: 0,
            sources_excluded: 0,
            tests_excluded: 0,
            missing: Vec::new(),
            orphans: Vec::new(),
            pass: true,
        };
        let out = format_human_all(std::slice::from_ref(&result));
        assert!(out.contains("summary"));
        assert!(out.contains("1 target(s)"));
    }

    #[test]
    fn format_human_all_empty() {
        let out = format_human_all(&[]);
        assert!(out.contains("no targets"));
    }

    #[test]
    fn finding_count_totals_both_directions() {
        let result = StructuralResult {
            target: "x".to_string(),
            sources_scanned: 0,
            tests_scanned: 0,
            sources_excluded: 0,
            tests_excluded: 0,
            missing: vec![MissingFinding {
                source: "a".to_string(),
                expected_test: None,
            }],
            orphans: vec![
                OrphanFinding {
                    test: "b".to_string(),
                },
                OrphanFinding {
                    test: "c".to_string(),
                },
            ],
            pass: false,
        };
        assert_eq!(result.finding_count(), 3);
    }

    #[test]
    fn serde_roundtrip_of_result() {
        let result = StructuralResult {
            target: "t".to_string(),
            sources_scanned: 1,
            tests_scanned: 1,
            sources_excluded: 0,
            tests_excluded: 0,
            missing: Vec::new(),
            orphans: Vec::new(),
            pass: true,
        };
        let json = serde_json::to_string(&result).unwrap();
        let back: StructuralResult = serde_json::from_str(&json).unwrap();
        assert_eq!(back.target, "t");
        assert!(back.pass);
    }
}
