//! `codeflow validate [<path>] [--docs]` — frontmatter/structure checks
//! plus the referential-integrity lint (charter §3.1, AC #9).

use std::path::{Path, PathBuf};

use clap::Args;
use codeflow_core::hooks::policy_schema;
use codeflow_core::remedy::Finding;
use codeflow_core::validate::docs::lint_docs;
use codeflow_core::validate::portal::{validate_portal_with, LookupInputs};
use codeflow_core::validate::{
    docs_lifecycle_findings, validate_doc_record, validate_docs_workgraph,
    validate_epic_with_cache, validate_spec, validate_task_with_cache, ValidateOptions,
    ValidationCache,
};

#[derive(Args)]
pub struct ValidateArgs {
    /// File or directory to validate (default: project-management/)
    pub path: Option<PathBuf>,

    /// Also run the doc-graph referential-integrity lint
    #[arg(long)]
    pub docs: bool,

    /// Verify a portal evidence manifest without executing project code.
    #[arg(long, value_name = "DIR", conflicts_with = "path")]
    pub portal: Option<PathBuf>,

    /// Also judge every record changed since REF (a commit or branch)
    /// against the lifecycle transition rules, as CI judges a pull request.
    #[arg(long, value_name = "REF", conflicts_with_all = ["path", "portal"])]
    pub since: Option<String>,
}

pub fn run(args: &ValidateArgs) -> i32 {
    let root = match super::repo_root() {
        Ok(root) => root,
        Err(error) => {
            eprintln!("codeflow: {error}", error = crate::cmd::shown(&error));
            return 2;
        }
    };
    let mut failed = false;
    let mut warnings = Vec::new();

    failed |= !validate_policy(&root, args.docs.then_some(&mut warnings));
    if let Some(portal) = &args.portal {
        failed |= !run_portal_validation(&root, portal);
        if args.docs {
            failed |= !run_docs_lint(&root, &mut warnings);
        }
    } else if args.docs && args.path.is_none() {
        failed |= !run_workgraph_validation(&root, &mut warnings);
        if let Some(since) = &args.since {
            failed |= !run_transition_validation(&root, since, Some(&mut warnings));
        }
    } else if let Some(since) = &args.since {
        failed |= !validate_records(&root, None, None);
        failed |= !run_transition_validation(&root, since, None);
    } else {
        failed |= !validate_records(
            &root,
            args.path.as_deref(),
            args.docs.then_some(&mut warnings),
        );
        if args.docs {
            failed |= !run_docs_lint(&root, &mut warnings);
        }
    }

    if args.path.is_none() && args.portal.is_none() {
        // Notes only: a wrong state never fails validate (TSK-1859).
        super::work_settle::validate_step(&root);
    }

    if args.docs {
        warnings.sort_by(Finding::by_text);
        warnings.dedup();
        for warning in &warnings {
            eprintln!("{}", warning.line("validate --docs", "warning"));
        }
        if warnings.is_empty() {
            eprintln!("validate --docs: 0 warning(s)");
        } else {
            let err_style = codeflow_core::terminal::stderr_style();
            let mut summary = codeflow_core::terminal::Line::new();
            summary.token(&codeflow_core::terminal::Sign::NeedsYou.with_word("Warning", err_style));
            summary.text(&format!("  validate --docs: {} warning(s)", warnings.len()));
            eprintln_line!(summary);
        }
    }

    i32::from(failed)
}

fn run_portal_validation(root: &Path, portal: &Path) -> bool {
    let stages = super::git_hook::stage_names();
    let inputs = LookupInputs {
        assets: &crate::embedded::EmbeddedAssets,
        hook_stages: &stages,
    };
    let report = validate_portal_with(root, portal, Some(&inputs));
    for issue in &report.issues {
        eprintln!("validate --portal: error: {issue}");
    }
    if report.is_clean() {
        let mut line = codeflow_core::terminal::Line::new();
        line.token(
            &codeflow_core::terminal::Sign::Approved
                .with_word("Passed", codeflow_core::terminal::stdout_style()),
        );
        line.text(&format!(
            "  validate --portal: {} page(s) clean",
            report.checked_pages
        ));
        println_line!(line);
        true
    } else {
        let mut line = codeflow_core::terminal::Line::new();
        line.token(
            &codeflow_core::terminal::Sign::Failed.token(codeflow_core::terminal::stderr_style()),
        );
        line.text(&format!(
            "  validate --portal: {} integrity error(s)",
            report.issues.len()
        ));
        eprintln_line!(line);
        false
    }
}

fn run_workgraph_validation(root: &Path, warnings: &mut Vec<Finding>) -> bool {
    let report = validate_docs_workgraph(root);
    for note in &report.notes {
        println!("{}", note.line("validate --docs", "note"));
    }
    for issue in &report.issues {
        eprintln!("validate --docs: error: {issue}");
    }
    let clean = report.is_clean();
    if clean {
        let out_style = codeflow_core::terminal::stdout_style();
        let pass_tok = codeflow_core::terminal::Sign::Approved.with_word("Passed", out_style);
        let mut l1 = codeflow_core::terminal::Line::new();
        l1.token(&pass_tok);
        l1.text(&format!(
            "  validate: {} record(s) clean",
            report.checked_records
        ));
        println_line!(l1);
        let mut l2 = codeflow_core::terminal::Line::new();
        l2.token(&pass_tok);
        l2.text("  validate --docs: doc graph clean");
        println_line!(l2);
    } else {
        let mut line = codeflow_core::terminal::Line::new();
        line.token(
            &codeflow_core::terminal::Sign::Failed.token(codeflow_core::terminal::stderr_style()),
        );
        line.text(&format!(
            "  validate --docs: {} workgraph integrity error(s)",
            report.issues.len()
        ));
        eprintln_line!(line);
    }
    warnings.extend(report.warnings);
    clean
}

/// Judge each record changed since `since` by the transition rules.
fn run_transition_validation(
    root: &Path,
    since: &str,
    docs_warnings: Option<&mut Vec<Finding>>,
) -> bool {
    match codeflow_core::workgraph::lifecycle::judge_range(root, since, None) {
        Ok(verdict) => {
            for notice in &verdict.notices {
                eprintln!("{}", notice.line("validate --since", "notice"));
            }
            let (errors, warnings) = if docs_warnings.is_some() {
                docs_lifecycle_findings(verdict)
            } else {
                (verdict.errors, verdict.warnings)
            };
            if let Some(docs_warnings) = docs_warnings {
                docs_warnings.extend(warnings);
            } else {
                for warning in &warnings {
                    eprintln!("{}", warning.line("validate --since", "warning"));
                }
            }
            for error in &errors {
                eprintln!(
                    "validate --since: error: {error}",
                    error = crate::cmd::shown(&error)
                );
            }
            if errors.is_empty() {
                let mut line = codeflow_core::terminal::Line::new();
                line.token(
                    &codeflow_core::terminal::Sign::Approved
                        .with_word("Passed", codeflow_core::terminal::stdout_style()),
                );
                line.text(&format!(
                    "  validate --since {since}: record transitions clean"
                ));
                println_line!(line);
            }
            errors.is_empty()
        }
        Err(error) => {
            eprintln!(
                "validate --since: error: {error}",
                error = crate::cmd::shown(&error)
            );
            false
        }
    }
}

/// Strictly validate `.codeflow/policy.json` — an invalid value would
/// otherwise silently default away a gate. Returns `true` when clean or absent.
fn validate_policy(root: &Path, warnings: Option<&mut Vec<Finding>>) -> bool {
    match policy_schema::validate_policy(root) {
        Ok(()) => {
            let deprecated = policy_schema::deprecation_warnings(root)
                .into_iter()
                .filter(|warning| policy_schema::first_unsupported_warning(&warning.text));
            if let Some(warnings) = warnings {
                warnings.extend(deprecated);
            } else {
                for warning in deprecated {
                    eprintln!("{}", warning.line("validate", "warning"));
                }
            }
            if root.join(".codeflow").join("policy.json").exists() {
                let mut line = codeflow_core::terminal::Line::new();
                line.token(
                    &codeflow_core::terminal::Sign::Approved
                        .with_word("Passed", codeflow_core::terminal::stdout_style()),
                );
                line.text("  validate: .codeflow/policy.json clean");
                println_line!(line);
            } else {
                println!("validate: no .codeflow/policy.json; built-in policy defaults apply");
            }
            true
        }
        Err(errors) => {
            for e in &errors {
                eprintln!("validate: error: policy: {e}", e = crate::cmd::shown(&e));
            }
            let mut line = codeflow_core::terminal::Line::new();
            line.token(
                &codeflow_core::terminal::Sign::Failed
                    .token(codeflow_core::terminal::stderr_style()),
            );
            line.text("  validate: .codeflow/policy.json is invalid; see `codeflow policy explain` for every key's valid values");
            eprintln_line!(line);
            if let Some(hint) =
                policy_schema::upgrade_order_hint(&errors, env!("CARGO_PKG_VERSION"))
            {
                eprintln!("validate: {hint}");
            }
            false
        }
    }
}

/// The record files to validate: the named file when it is a work record,
/// else every record under `base`. `None` when that fails, already printed.
fn record_files(
    base: &Path,
    is_file: bool,
    shown: &dyn std::fmt::Display,
) -> Option<Vec<std::path::PathBuf>> {
    if is_file {
        // An explicitly named file must be validatable — silently skipping it
        // and reporting "0 record(s) clean" would be a false green.
        let name = base.file_name().unwrap_or_default().as_encoded_bytes();
        if !name.starts_with(b"TSK-") && !name.starts_with(b"EPC-") && !name.starts_with(b"SPC-") {
            eprintln!(
                "validate: {shown} is not a work record (expected an EPC-*/SPC-*/TSK-* filename) — nothing validated"
            );
            return None;
        }
        return Some(vec![base.to_path_buf()]);
    }
    match collect_record_files(base) {
        Ok(files) => Some(files),
        Err(error) => {
            let error = crate::cmd::shown(&error);
            eprintln!("validate: cannot read records under {shown}: {error}");
            None
        }
    }
}

/// Frontmatter validation over a file or tree. Returns `true` when clean.
fn validate_records(
    root: &Path,
    path: Option<&Path>,
    mut docs_warnings: Option<&mut Vec<Finding>>,
) -> bool {
    let base = path.map_or_else(|| root.join("project-management"), Path::to_path_buf);
    let shown = codeflow_core::git::display_path(&base);

    let metadata = match std::fs::metadata(&base) {
        Ok(metadata) => metadata,
        // Absent only when the name itself is missing: the root is the
        // discovered repository root, and a dangling link cannot be read.
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound
                && path.is_none()
                && std::fs::symlink_metadata(&base)
                    .is_err_and(|leaf| leaf.kind() == std::io::ErrorKind::NotFound) =>
        {
            println!("validate: {shown} absent — no records to validate at this tier");
            return true;
        }
        Err(error) => {
            let error = crate::cmd::shown(&error);
            eprintln!("validate: cannot read {shown}: {error}");
            return false;
        }
    };

    let Some(files) = record_files(&base, metadata.is_file(), &shown) else {
        return false;
    };

    if files.is_empty() {
        println!("validate: no work records under {shown}");
        return true;
    }

    let opts = ValidateOptions::default();
    let mut cache = ValidationCache::default();
    let mut clean = true;
    let mut checked = 0usize;

    for file in files {
        let name = file.file_name().unwrap_or_default().as_encoded_bytes();
        let result = if docs_warnings.is_some() {
            validate_doc_record(&file, &opts, &mut cache)
        } else if name.starts_with(b"TSK-") {
            validate_task_with_cache(&file, &opts, &mut cache)
        } else if name.starts_with(b"EPC-") {
            validate_epic_with_cache(&file, &opts, &mut cache)
        } else if name.starts_with(b"SPC-") {
            validate_spec(&file, &opts)
        } else {
            continue;
        };
        checked += 1;

        match result {
            Ok((errors, warnings)) => {
                for e in &errors {
                    eprintln!(
                        "{}: error: {e}",
                        codeflow_core::git::display_path(&file),
                        e = crate::cmd::shown(&e)
                    );
                }
                for w in &warnings {
                    if let Some(docs_warnings) = docs_warnings.as_deref_mut() {
                        let relative = file.strip_prefix(root).unwrap_or(&file);
                        let display = codeflow_core::git::display_path(relative);
                        docs_warnings.push(w.finding(relative).prefixed(&display));
                    } else {
                        eprintln!(
                            "{}",
                            w.finding(&file)
                                .line(&codeflow_core::git::display_path(&file), "warning")
                        );
                    }
                }
                if !errors.is_empty() {
                    clean = false;
                }
            }
            Err(e) => {
                eprintln!(
                    "{}: error: {e}",
                    codeflow_core::git::display_path(&file),
                    e = crate::cmd::shown(&e)
                );
                clean = false;
            }
        }
    }

    if clean {
        let mut line = codeflow_core::terminal::Line::new();
        line.token(
            &codeflow_core::terminal::Sign::Approved
                .with_word("Passed", codeflow_core::terminal::stdout_style()),
        );
        line.text(&format!("  validate: {checked} record(s) clean"));
        println_line!(line);
    }
    clean
}

/// Recursively collect `EPC-*`/`SPC-*`/`TSK-*` markdown files.
fn collect_record_files(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    let mut paths = std::fs::read_dir(dir)?
        .map(|entry| entry.map(|e| e.path()))
        .collect::<std::io::Result<Vec<_>>>()?;
    codeflow_core::ids::sort_id_paths(&mut paths);
    for path in paths {
        if std::fs::metadata(&path)?.is_dir() {
            out.extend(collect_record_files(&path)?);
        } else if path.extension().is_some_and(|ext| ext == "md") {
            let name = path.file_name().unwrap_or_default().as_encoded_bytes();
            if name.starts_with(b"TSK-") || name.starts_with(b"EPC-") || name.starts_with(b"SPC-") {
                out.push(path);
            }
        }
    }
    Ok(out)
}

/// The docs-integrity lint. Returns `true` when clean.
fn run_docs_lint(root: &Path, warnings: &mut Vec<Finding>) -> bool {
    let report = lint_docs(root);

    for note in &report.notes {
        println!("{}", note.line("validate --docs", "note"));
    }
    // An issue starts with a checkout file path: a fixed label owns the
    // line's first bytes (TSK-388).
    for issue in &report.issues {
        eprintln!("validate --docs: error: {issue}");
    }

    let clean = report.is_clean();
    if clean {
        let mut line = codeflow_core::terminal::Line::new();
        line.token(
            &codeflow_core::terminal::Sign::Approved
                .with_word("Passed", codeflow_core::terminal::stdout_style()),
        );
        line.text("  validate --docs: doc graph clean");
        println_line!(line);
    } else {
        let mut line = codeflow_core::terminal::Line::new();
        line.token(
            &codeflow_core::terminal::Sign::Failed.token(codeflow_core::terminal::stderr_style()),
        );
        line.text(&format!(
            "  validate --docs: {} dangling reference(s) / integrity error(s)",
            report.issues.len()
        ));
        eprintln_line!(line);
    }
    warnings.extend(report.warnings);
    clean
}

#[cfg(test)]
mod tests {

    /// A record home behind a dangling link cannot be read; it is never a
    /// tier without records. A missing home still validates clean.
    #[cfg(unix)]
    #[test]
    fn r23_a_dangling_record_home_refuses() {
        let dir = tempfile::tempdir().unwrap();
        assert!(super::validate_records(dir.path(), None, None));
        std::os::unix::fs::symlink("gone", dir.path().join("project-management")).unwrap();
        assert!(!super::validate_records(dir.path(), None, None));
    }

    #[test]
    fn r16_unreadable_record_directory_refuses() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("records");
        std::fs::write(&file, "not a directory").unwrap();
        assert!(super::collect_record_files(&file).is_err());
    }

    use std::path::{Path, PathBuf};

    use codeflow_core::validate::portal::lookups::{
        self, page_with_title, verify_lookup_page, LookupInputs, POLICY_REFERENCE, SKILL_CATALOG,
    };

    use crate::embedded::EmbeddedAssets;

    fn repository() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    /// The lookup pages this repository publishes equal what the binary
    /// generates, and the policy reference names exactly the dispatcher's
    /// hook stages. With `CODEFLOW_REGENERATE_LOOKUPS=1` the generated part of
    /// each page is rewritten first; the authored stage table is kept.
    #[test]
    fn derived_lookup_pages_match_the_binary() {
        let stages = crate::cmd::git_hook::stage_names();
        let inputs = LookupInputs {
            assets: &EmbeddedAssets,
            hook_stages: &stages,
        };
        for (path, derive) in [
            ("docs/skills.md", SKILL_CATALOG),
            ("docs/policy-reference.md", POLICY_REFERENCE),
        ] {
            let file = repository().join(path);
            if std::env::var_os("CODEFLOW_REGENERATE_LOOKUPS").is_some() {
                let current = std::fs::read_to_string(&file).unwrap_or_default();
                let end = format!("<!-- codeflow-derived {derive} end -->\n");
                let authored = current
                    .split_once(&end)
                    .map_or(String::new(), |(_, rest)| rest.to_string());
                let generated = if derive == SKILL_CATALOG {
                    lookups::skill_catalog(&EmbeddedAssets).unwrap()
                } else {
                    lookups::policy_reference()
                };
                let title = lookups::title_of(derive).unwrap();
                std::fs::write(
                    &file,
                    format!("{}{authored}", page_with_title(title, &generated)),
                )
                .unwrap();
            }
            let text = std::fs::read_to_string(&file)
                .unwrap()
                .replace("\r\n", "\n");
            if let Err(why) = verify_lookup_page(derive, &text, &inputs) {
                panic!("{path}: {why}; run CODEFLOW_REGENERATE_LOOKUPS=1 cargo test -p codeflow-cli derived_lookup");
            }
        }
    }

    #[test]
    fn the_dispatcher_names_the_five_git_hook_stages() {
        let mut stages = crate::cmd::git_hook::stage_names();
        stages.sort();
        assert_eq!(
            stages,
            [
                "commit-msg",
                "pre-commit",
                "pre-merge-commit",
                "pre-push",
                "reference-transaction"
            ]
        );
    }
}
