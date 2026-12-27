//! Referential-integrity lint over the doc graph (`validate --docs`).
//!
//! Charter §5 maintenance matrix: malformed records and dangling graph IDs
//! fail loud in CI and at pre-push. `verified_by` must be nonempty for shipped
//! capabilities; the validator does not infer whether a named test tag exists.
//! Checks:
//!
//! * capability `epics[]` resolve to `project-management/epics/` files
//! * capability `adrs[]` resolve to `docs/decisions/` ADR files
//! * capability status legal; shipped capabilities have nonempty `verified_by`
//! * ADR `status` legal (`proposed|accepted|superseded`); superseded ADRs
//!   carry `superseded_by`
//! * capability `epics[]` and epic `capabilities[]` links are reciprocal;
//!   epic `adrs[]` references resolve
//! * epic/task `specs[]` resolve to specification records
//! * task `epic_id` resolves, or an explicit standalone reason exists
//! * epic `parent_line` names the line of an existing epic
//! * task `depends_on[]` references resolve and form an acyclic graph
//! * operator feedback items are well formed ([`crate::feedback::lint`])
//!
//! Tier-graceful: an absent layer (no registry, no decisions dir, no
//! project-management) skips its checks with a note — only references that
//! point INTO a present layer and miss are errors.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::capability::{parse_capabilities, CAPABILITY_STATUS_VALUES};
use crate::validate::{
    get_string_field, parse_frontmatter, standalone_reason_problem, Presentation,
};
use crate::workgraph::{is_valid_epic_format_id, is_valid_spec_format_id, is_valid_task_format_id};

/// Legal ADR status values (charter §5; ADR template).
pub const ADR_STATUS_VALUES: &[&str] = &["proposed", "accepted", "superseded"];

/// A docs-lint finding, addressable as `file:line`.
#[derive(Debug, Clone)]
pub struct DocsLintIssue {
    /// Repo-relative file path.
    pub file: PathBuf,
    /// 1-based line number (best effort; 1 when unknown).
    pub line: usize,
    pub message: String,
}

impl std::fmt::Display for DocsLintIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}:{}: {}",
            crate::git::display_path(&self.file),
            self.line,
            self.message
        )
    }
}

/// Result of the docs lint.
#[derive(Debug, Default)]
pub struct DocsLintReport {
    pub issues: Vec<DocsLintIssue>,
    /// Skipped-layer notes, each with the step that clears it: a layer the
    /// project's tier installs is missing, or a reference points into an
    /// absent layer.
    pub notes: Vec<crate::remedy::Finding>,
    /// Findings reported without failing, each with the step that clears it.
    pub warnings: Vec<crate::remedy::Finding>,
    presentation: Presentation,
    /// References not checked because their layer is absent, by layer.
    unchecked: std::collections::BTreeMap<&'static str, std::collections::BTreeSet<String>>,
    /// Ledger-citation findings, gathered while the ADR, epic and task
    /// passes read each record and held so they are reported last.
    ledger: LedgerCitations,
}

/// Ledger-citation findings by record kind, in the order each kind's pass
/// lists its records. They are reported after every other finding, tasks
/// then epics then ADRs, as the separate pass that read each record again
/// reported them before TSK-1516 folded the scan into the existing reads.
#[derive(Debug, Default)]
struct LedgerCitations {
    tasks: Vec<DocsLintIssue>,
    epics: Vec<DocsLintIssue>,
    adrs: Vec<DocsLintIssue>,
}

impl DocsLintReport {
    fn presentation_issue(&mut self, issue: DocsLintIssue) {
        match self.presentation {
            Presentation::Required => self.issues.push(issue),
            Presentation::Advisory => self.warnings.push(crate::remedy::Finding::new(
                issue.to_string(),
                crate::remedy::DOCS_PRESENTATION
                    .with(&[("path", &crate::git::display_path(&issue.file))]),
            )),
        }
    }

    /// Record a reference into `layer` that could not be checked.
    fn unchecked(&mut self, layer: &'static str, reference: &str) {
        self.unchecked
            .entry(layer)
            .or_default()
            .insert(reference.to_string());
    }

    /// One note per absent layer that something refers to.
    fn note_unchecked(&mut self) {
        for (layer, references) in std::mem::take(&mut self.unchecked) {
            let clearing = match layer {
                EPICS_LAYER => &crate::remedy::DOCS_EPICS_UNCHECKED,
                SPECS_LAYER => &crate::remedy::DOCS_SPECS_UNCHECKED,
                ADRS_LAYER => &crate::remedy::DOCS_ADRS_UNCHECKED,
                _ => &crate::remedy::DOCS_CAPABILITIES_UNCHECKED,
            };
            self.notes.push(crate::remedy::Finding::new(
                format!(
                    "{layer} is absent, so these references are not checked: {}",
                    references.into_iter().collect::<Vec<_>>().join(", ")
                ),
                clearing.remedy(),
            ));
        }
    }

    /// `true` when no blocking issue was found.
    #[must_use]
    pub fn is_clean(&self) -> bool {
        self.issues.is_empty()
    }
}

/// What exists in the repo, gathered once. Each set holds resolvable ids;
/// `None` means that layer is absent (its checks are skipped with a note).
struct DocGraph {
    /// Capability ids present in the registry.
    capabilities: Option<BTreeSet<String>>,
    /// ADR ids resolvable in `docs/decisions/`.
    adrs: Option<BTreeSet<String>>,
    /// Epic format ids resolvable in `project-management/epics/`.
    epics: Option<BTreeSet<String>>,
    /// Spec ids resolvable in `project-management/specs/`.
    specs: Option<BTreeSet<String>>,
}

struct TaskGraphIndex {
    graph: BTreeMap<String, Vec<String>>,
    files_by_id: BTreeMap<String, PathBuf>,
    dependency_lines_by_id: BTreeMap<String, usize>,
}

/// Run the docs-integrity lint over a repository root.
#[must_use]
pub fn lint_docs(repo_root: &Path) -> DocsLintReport {
    lint_graph(repo_root, Presentation::Advisory)
}

pub(super) fn lint_graph(repo_root: &Path, presentation: Presentation) -> DocsLintReport {
    let mut report = DocsLintReport {
        presentation,
        ..DocsLintReport::default()
    };

    let graph = build_graph(repo_root, &mut report);

    lint_capabilities(repo_root, &graph, &mut report);
    lint_adrs(repo_root, &mut report);
    lint_epics(repo_root, &graph, &mut report);
    lint_capability_epic_reciprocity(repo_root, &mut report);
    lint_tasks(repo_root, &graph, &mut report);
    lint_feedback(repo_root, &mut report);
    report_ledger_citations(&mut report);
    report.note_unchecked();

    report
}

/// Operator feedback items and their optional index.
fn lint_feedback(repo_root: &Path, report: &mut DocsLintReport) {
    let lint = match report.presentation {
        Presentation::Required => crate::feedback::lint(repo_root),
        Presentation::Advisory => crate::feedback::lint_for_docs(repo_root),
    };
    report
        .issues
        .extend(lint.errors.into_iter().map(|finding| DocsLintIssue {
            file: PathBuf::from(finding.path),
            line: finding.line,
            message: finding.message,
        }));
    report.warnings.extend(lint.warnings);
}

/// The first coordination ledger id (`FU-NNN`, `LN-NNN` or `WS-NNN`) the
/// text cites, if any. Those ids are local to one clone's ledger (ADR-0086),
/// so a record or a pull request body that cites one points at nothing a
/// reader elsewhere can open. A pure text check: nothing here reads the
/// ledger.
///
/// # Panics
///
/// Never: the pattern is a fixed, valid expression.
#[must_use]
pub fn ledger_citation(text: &str) -> Option<String> {
    static PATTERN: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    PATTERN
        .get_or_init(|| {
            regex::Regex::new(r"(?:^|[^A-Za-z0-9_])((?:FU|LN|WS)-[0-9]{3,})(?:[^0-9]|$)")
                .expect("valid pattern")
        })
        .captures(text)
        .and_then(|captures| captures.get(1))
        .map(|found| found.as_str().to_string())
}

/// Task, epic and ADR records never cite a coordination ledger id: the
/// coupling is one way, the ledger reads records and never the reverse.
///
/// The ADR, epic and task passes call this on the bytes they have just read,
/// before they parse the front matter, so a record whose front matter does
/// not parse is still scanned and each record is read once for both checks
/// (TSK-1516). A record that is not UTF-8 text gets no finding, and only the
/// first citation in a record is reported.
fn ledger_citation_issue(rel: &Path, content: &[u8]) -> Option<DocsLintIssue> {
    // Every citation contains `FU-`, `LN-` or `WS-` and three digits, so a
    // record without that text has no citation on any line. Most records
    // have none, and this literal search, much faster than the full pattern,
    // skips the line-by-line search for them.
    static LITERAL: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let text = std::str::from_utf8(content).ok()?;
    let literal =
        LITERAL.get_or_init(|| regex::Regex::new(r"(?:FU|LN|WS)-[0-9]{3}").expect("valid pattern"));
    if !literal.is_match(text) {
        return None;
    }
    text.lines().enumerate().find_map(|(index, line)| {
        ledger_citation(line).map(|id| DocsLintIssue {
            file: rel.to_path_buf(),
            line: index + 1,
            message: format!(
                "cites the coordination ledger id {id}; records never cite FU, LN or WS ids, which are local to one clone (ADR-0086): name the task, pull request or commit instead"
            ),
        })
    })
}

/// Report the held ledger-citation findings last: tasks, epics, then ADRs.
fn report_ledger_citations(report: &mut DocsLintReport) {
    let ledger = std::mem::take(&mut report.ledger);
    for issue in ledger
        .tasks
        .into_iter()
        .chain(ledger.epics)
        .chain(ledger.adrs)
    {
        report.presentation_issue(issue);
    }
}

const CAPABILITIES_LAYER: &str = "docs/capabilities.md";
const ADRS_LAYER: &str = "docs/decisions/";
const EPICS_LAYER: &str = "project-management/epics/";
const SPECS_LAYER: &str = "project-management/specs/";

/// Whether the project's tier installs the docs layers (capabilities and
/// decisions): the standard and full tiers do. An unscaffolded tree or the
/// minimal tier never had them, so their absence is not a finding.
fn tier_installs_docs(repo_root: &Path) -> bool {
    use crate::scaffold::manifest::Tier;
    crate::scaffold::state::ProjectState::load(repo_root)
        .is_ok_and(|state| matches!(state.tier, Tier::Standard | Tier::Full))
}

// Only proven absence removes a layer from the graph. An unreadable layer
// remains owed and the report carries a blocking issue.
fn input_present(path: &Path, report: &mut DocsLintReport) -> bool {
    match crate::absence::proven_absent(path) {
        Ok(true) => false,
        Ok(false) => {
            if let Err(error) = std::fs::metadata(path) {
                cannot_read(report, path, error);
            }
            true
        }
        Err(error) => {
            cannot_read(report, path, error);
            true
        }
    }
}

fn directory_present(path: &Path, report: &mut DocsLintReport) -> bool {
    if !input_present(path, report) {
        return false;
    }
    match std::fs::metadata(path) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => cannot_read(report, path, "expected a directory"),
        Err(error) => cannot_read(report, path, error),
    }
    true
}

fn lint_capability_epic_reciprocity(repo_root: &Path, report: &mut DocsLintReport) {
    let capabilities_path = repo_root.join("docs/capabilities.md");
    if !input_present(&capabilities_path, report) {
        return;
    }
    let content = match std::fs::read_to_string(&capabilities_path) {
        Ok(content) => content,
        Err(error) => {
            cannot_read(report, &capabilities_path, error);
            return;
        }
    };
    let (entries, _) = parse_capabilities(&content);
    let capability_epics: BTreeMap<String, (BTreeSet<String>, usize)> = entries
        .into_iter()
        .map(|entry| (entry.id, (entry.epics.into_iter().collect(), entry.line)))
        .collect();
    let mut epic_capabilities = BTreeMap::<String, (BTreeSet<String>, PathBuf)>::new();
    for path in inventory_files(
        crate::workgraph::layout::epic_record_files(&repo_root.join("project-management")),
        repo_root,
        report,
    ) {
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) => {
                cannot_read(report, &path, error);
                continue;
            }
        };
        let (data, _) = match parse_frontmatter(&bytes) {
            Ok(data) => data,
            Err(error) => {
                cannot_read(report, &path, error);
                continue;
            }
        };
        let format_id = get_string_field(&data, "format_id");
        let epic_id = if is_valid_epic_format_id(&format_id) {
            format_id
        } else {
            get_string_field(&data, "id")
        };
        if epic_id.is_empty() {
            continue;
        }
        let relative = path.strip_prefix(repo_root).unwrap_or(&path).to_path_buf();
        epic_capabilities.insert(
            epic_id,
            (
                string_list(&data, "capabilities").into_iter().collect(),
                relative,
            ),
        );
    }

    for (capability, (epics, line)) in &capability_epics {
        for epic in epics {
            if let Some((backlinks, _)) = epic_capabilities.get(epic) {
                if !backlinks.contains(capability) {
                    report.presentation_issue(DocsLintIssue {
                        file: PathBuf::from("docs/capabilities.md"),
                        line: *line,
                        message: format!(
                            "{capability} links {epic}, but that epic does not link back in capabilities[]"
                        ),
                    });
                }
            }
        }
    }
    for (epic, (capabilities, path)) in epic_capabilities {
        for capability in capabilities {
            if let Some((backlinks, _)) = capability_epics.get(&capability) {
                if !backlinks.contains(&epic) {
                    report.presentation_issue(DocsLintIssue {
                        file: path.clone(),
                        line: 1,
                        message: format!(
                            "{epic} links {capability}, but that capability does not link back in epics[]"
                        ),
                    });
                }
            }
        }
    }
}

fn build_graph(repo_root: &Path, report: &mut DocsLintReport) -> DocGraph {
    // Capability ids.
    let caps_path = repo_root.join("docs/capabilities.md");
    let capabilities = if input_present(&caps_path, report) {
        match std::fs::read_to_string(&caps_path) {
            Ok(content) => {
                let (entries, _) = parse_capabilities(&content);
                Some(entries.into_iter().map(|entry| entry.id).collect())
            }
            Err(error) => {
                cannot_read(report, &caps_path, error);
                None
            }
        }
    } else {
        if tier_installs_docs(repo_root) {
            report.notes.push(crate::remedy::Finding::new(
                "docs/capabilities.md absent; capability checks skipped",
                crate::remedy::DOCS_LAYER_ABSENT.with(&[("path", CAPABILITIES_LAYER)]),
            ));
        }
        None
    };

    // ADR ids: from frontmatter `id` and from the filename stem prefix
    // (ADR-0001-stack-choice.md resolves ADR-0001).
    let decisions = repo_root.join("docs/decisions");
    let adrs = if directory_present(&decisions, report) {
        let mut ids = BTreeSet::new();
        for path in inventory_files(adr_files(&decisions), &decisions, report) {
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                ids.insert(stem.to_string());
                if let Some(short) = adr_id_prefix(stem) {
                    ids.insert(short);
                }
            }
            match std::fs::read(&path) {
                Ok(content) => match parse_frontmatter(&content) {
                    Ok((data, _)) => {
                        let id = get_string_field(&data, "id");
                        if !id.is_empty() {
                            ids.insert(id);
                        }
                    }
                    Err(error) => cannot_read(report, &path, error),
                },
                Err(error) => cannot_read(report, &path, error),
            }
        }
        Some(ids)
    } else {
        if tier_installs_docs(repo_root) {
            report.notes.push(crate::remedy::Finding::new(
                "docs/decisions/ absent; ADR checks skipped",
                crate::remedy::DOCS_LAYER_ABSENT.with(&[("path", ADRS_LAYER)]),
            ));
        }
        None
    };

    // Epic ids from project-management/epics file stems.
    let epics_dir = repo_root.join("project-management/epics");
    let epics = if directory_present(&epics_dir, report) {
        Some(
            inventory_files(
                crate::workgraph::layout::epic_record_files(&repo_root.join("project-management")),
                repo_root,
                report,
            )
            .iter()
            .filter_map(|p| p.file_stem().and_then(|s| s.to_str()))
            .map(ToString::to_string)
            .collect(),
        )
    } else {
        None
    };

    let specs_dir = repo_root.join("project-management/specs");
    let specs = if directory_present(&specs_dir, report) {
        Some(
            inventory_files(
                crate::workgraph::layout::spec_record_files(&repo_root.join("project-management")),
                repo_root,
                report,
            )
            .iter()
            .filter_map(|path| path.file_stem().and_then(|stem| stem.to_str()))
            .map(str::to_owned)
            .collect(),
        )
    } else {
        None
    };

    DocGraph {
        capabilities,
        adrs,
        epics,
        specs,
    }
}

fn lint_capabilities(repo_root: &Path, graph: &DocGraph, report: &mut DocsLintReport) {
    let rel = PathBuf::from("docs/capabilities.md");
    let Ok(content) = std::fs::read_to_string(repo_root.join(&rel)) else {
        return; // absence already noted
    };

    let (entries, parse_issues) = parse_capabilities(&content);
    for issue in parse_issues {
        report.issues.push(DocsLintIssue {
            file: rel.clone(),
            line: issue.line,
            message: issue.message,
        });
    }

    let mut seen_capabilities = BTreeSet::new();
    for entry in entries {
        if !seen_capabilities.insert(entry.id.clone()) {
            report.issues.push(DocsLintIssue {
                file: rel.clone(),
                line: entry.line,
                message: format!("{}: duplicate capability id", entry.id),
            });
        }
        // Status legality.
        if !CAPABILITY_STATUS_VALUES.contains(&entry.status.as_str()) {
            report.issues.push(DocsLintIssue {
                file: rel.clone(),
                line: entry.line,
                message: format!(
                    "{}: status \"{}\" is not one of: {}",
                    entry.id,
                    entry.status,
                    CAPABILITY_STATUS_VALUES.join(", ")
                ),
            });
        }

        // Shipped capabilities must carry verification evidence.
        if entry.status == "shipped" && entry.verified_by.iter().all(|t| t.trim().is_empty()) {
            report.issues.push(DocsLintIssue {
                file: rel.clone(),
                line: entry.line,
                message: format!(
                    "{}: shipped capability has empty verified_by — name the test tags that prove it",
                    entry.id
                ),
            });
        }

        // epics[] resolve to project-management epic files.
        if graph.epics.is_none() {
            for epic_ref in &entry.epics {
                report.unchecked(EPICS_LAYER, epic_ref);
            }
        }
        if let Some(epic_ids) = &graph.epics {
            for epic_ref in &entry.epics {
                if !epic_ids.contains(epic_ref) {
                    report.issues.push(DocsLintIssue {
                        file: rel.clone(),
                        line: entry.line,
                        message: format!(
                            "{}: epics[] references {epic_ref} but no epic file exists at project-management/epics/{epic_ref}.md or project-management/epics/{epic_ref}/{epic_ref}.md",
                            entry.id
                        ),
                    });
                }
            }
        }

        // adrs[] resolve to docs/decisions files.
        if graph.adrs.is_none() {
            for adr_ref in &entry.adrs {
                report.unchecked(ADRS_LAYER, adr_ref);
            }
        }
        if let Some(adr_ids) = &graph.adrs {
            for adr_ref in &entry.adrs {
                if !adr_ids.contains(adr_ref) {
                    report.issues.push(DocsLintIssue {
                        file: rel.clone(),
                        line: entry.line,
                        message: format!(
                            "{}: adrs[] references {adr_ref} but no matching file exists in docs/decisions/",
                            entry.id
                        ),
                    });
                }
            }
        }
    }
}

fn lint_adrs(repo_root: &Path, report: &mut DocsLintReport) {
    let decisions = repo_root.join("docs/decisions");
    if !directory_present(&decisions, report) {
        return; // absence already noted
    }

    for path in inventory_files(adr_files(&decisions), &decisions, report) {
        let rel = path.strip_prefix(repo_root).unwrap_or(&path).to_path_buf();
        let content = match std::fs::read(&path) {
            Ok(content) => content,
            Err(error) => {
                cannot_read(report, &path, error);
                continue;
            }
        };
        report
            .ledger
            .adrs
            .extend(ledger_citation_issue(&rel, &content));
        let Ok((data, _)) = parse_frontmatter(&content) else {
            report.issues.push(DocsLintIssue {
                file: rel,
                line: 1,
                message: "ADR has no parseable YAML frontmatter".to_string(),
            });
            continue;
        };

        let status = get_string_field(&data, "status");
        let status_line = find_line(&content, "status:").unwrap_or(1);

        if status.is_empty() {
            report.issues.push(DocsLintIssue {
                file: rel,
                line: 1,
                message: "ADR frontmatter is missing status".to_string(),
            });
            continue;
        }

        if !ADR_STATUS_VALUES.contains(&status.as_str()) {
            report.issues.push(DocsLintIssue {
                file: rel,
                line: status_line,
                message: format!(
                    "ADR status \"{status}\" is not one of: {}",
                    ADR_STATUS_VALUES.join(", ")
                ),
            });
            continue;
        }

        if status == "superseded" {
            let superseded_by = get_string_field(&data, "superseded_by");
            if superseded_by.is_empty() {
                report.issues.push(DocsLintIssue {
                    file: rel,
                    line: status_line,
                    message: "superseded ADR has no superseded_by — name the superseding ADR id"
                        .to_string(),
                });
            }
        }
    }
}

fn lint_epics(repo_root: &Path, graph: &DocGraph, report: &mut DocsLintReport) {
    let epics_dir = repo_root.join("project-management/epics");
    if !directory_present(&epics_dir, report) {
        return; // absence already noted
    }

    for path in inventory_files(
        crate::workgraph::layout::epic_record_files(&repo_root.join("project-management")),
        repo_root,
        report,
    ) {
        let rel = path.strip_prefix(repo_root).unwrap_or(&path).to_path_buf();
        let content = match std::fs::read(&path) {
            Ok(content) => content,
            Err(error) => {
                cannot_read(report, &path, error);
                continue;
            }
        };
        report
            .ledger
            .epics
            .extend(ledger_citation_issue(&rel, &content));
        let (data, _) = match parse_frontmatter(&content) {
            Ok(data) => data,
            Err(error) => {
                cannot_read(report, &path, error);
                continue;
            }
        };

        // capabilities[] resolve back into the registry.
        if graph.capabilities.is_none() {
            for cap_ref in string_list(&data, "capabilities") {
                report.unchecked(CAPABILITIES_LAYER, &cap_ref);
            }
        }
        if let Some(capability_ids) = &graph.capabilities {
            for cap_ref in string_list(&data, "capabilities") {
                if !capability_ids.contains(&cap_ref) {
                    report.issues.push(DocsLintIssue {
                        file: rel.clone(),
                        line: find_line(&content, &cap_ref).unwrap_or(1),
                        message: format!(
                            "epic references capability {cap_ref} which is not in docs/capabilities.md"
                        ),
                    });
                }
            }
        }

        // adrs[] resolve to decisions files.
        if graph.adrs.is_none() {
            for adr_ref in string_list(&data, "adrs") {
                report.unchecked(ADRS_LAYER, &adr_ref);
            }
        }
        if let Some(adr_ids) = &graph.adrs {
            for adr_ref in string_list(&data, "adrs") {
                if !adr_ids.contains(&adr_ref) {
                    report.issues.push(DocsLintIssue {
                        file: rel.clone(),
                        line: find_line(&content, &adr_ref).unwrap_or(1),
                        message: format!(
                            "epic references {adr_ref} but no matching file exists in docs/decisions/"
                        ),
                    });
                }
            }
        }

        if graph.specs.is_none() {
            for spec_ref in string_list(&data, "specs") {
                report.unchecked(SPECS_LAYER, &spec_ref);
            }
        }
        if let Some(spec_ids) = &graph.specs {
            for spec_ref in string_list(&data, "specs") {
                if !spec_ids.contains(&spec_ref) {
                    report.issues.push(DocsLintIssue {
                        file: rel.clone(),
                        line: find_line(&content, &spec_ref).unwrap_or(1),
                        message: format!(
                            "epic references {spec_ref} but no matching specification exists"
                        ),
                    });
                }
            }
        }

        lint_epic_parent_line(&rel, &content, &data, graph, report);
    }
}

/// An epic's `parent_line` names the line of an epic that exists (TSK-1286).
/// Its shape is checked with the record itself (`validate_epic`); here only
/// the epic the line's name carries is resolved.
fn lint_epic_parent_line(
    rel: &Path,
    content: &[u8],
    data: &std::collections::HashMap<String, serde_yaml::Value>,
    graph: &DocGraph,
    report: &mut DocsLintReport,
) {
    let field = crate::workgraph::line_adoption::PARENT_LINE_FIELD;
    let Some(serde_yaml::Value::String(line)) = data.get(field) else {
        return;
    };
    let Ok(named) = crate::workgraph::line_adoption::epic_id(line) else {
        return;
    };
    match &graph.epics {
        None => report.unchecked(EPICS_LAYER, named),
        Some(ids) if !ids.contains(named) => report.issues.push(DocsLintIssue {
            file: rel.to_path_buf(),
            line: find_line(content, &format!("{field}:")).unwrap_or(1),
            message: format!("epic {field} '{line}' names {named}, but no matching epic exists"),
        }),
        Some(_) => {}
    }
}

#[derive(Debug)]
struct TaskGraphRecord {
    file: PathBuf,
    id: String,
    epic_id: Option<String>,
    standalone_reason: Option<String>,
    specs: Vec<String>,
    depends_on: Vec<String>,
    dependency_line: usize,
}

fn lint_tasks(repo_root: &Path, graph: &DocGraph, report: &mut DocsLintReport) {
    let files = inventory_files(
        crate::workgraph::layout::task_record_files(&repo_root.join("project-management")),
        repo_root,
        report,
    );
    // No task records: nothing to check, and nothing to note.
    if files.is_empty() {
        return;
    }

    let records: Vec<_> = files
        .iter()
        .filter_map(|path| parse_task_graph_record(repo_root, path, report))
        .collect();
    lint_task_graph_records(&records, graph, report);
}

fn parse_task_graph_record(
    repo_root: &Path,
    path: &Path,
    report: &mut DocsLintReport,
) -> Option<TaskGraphRecord> {
    let rel = path.strip_prefix(repo_root).unwrap_or(path).to_path_buf();
    let content = match std::fs::read(path) {
        Ok(content) => content,
        Err(error) => {
            report.issues.push(DocsLintIssue {
                file: rel,
                line: 1,
                message: format!("cannot read task record: {error}"),
            });
            return None;
        }
    };
    report
        .ledger
        .tasks
        .extend(ledger_citation_issue(&rel, &content));
    let (data, _) = match parse_frontmatter(&content) {
        Ok(data) => data,
        Err(error) => {
            cannot_read(report, path, error);
            return None;
        }
    };

    let id = stable_record_id(&data, is_valid_task_format_id);
    if id.is_empty() {
        report.issues.push(DocsLintIssue {
            file: rel,
            line: 1,
            message: "task has no supported TSK-NNN or legacy TSK-NNN-NNN identity".to_string(),
        });
        return None;
    }

    let id_line = find_line(&content, "id:").unwrap_or(1);
    let file_stem = path.file_stem().and_then(|stem| stem.to_str());
    if file_stem != Some(id.as_str()) {
        report.issues.push(DocsLintIssue {
            file: rel.clone(),
            line: id_line,
            message: format!(
                "task id {id} does not match filename {}.md",
                file_stem.unwrap_or("<non-utf8>")
            ),
        });
    }

    let canonical = data.get("depends_on");
    let legacy = data.get("dependencies");
    if canonical.is_some() && legacy.is_some() {
        report.issues.push(DocsLintIssue {
            file: rel,
            line: find_line(&content, "dependencies:").unwrap_or(1),
            message: "task defines both depends_on and legacy dependencies — keep only depends_on"
                .to_string(),
        });
        return None;
    }

    let (field, value) = canonical
        .map(|value| ("depends_on", value))
        .or_else(|| legacy.map(|value| ("dependencies", value)))
        .unzip();
    let dependency_line = field
        .and_then(|field| find_line(&content, &format!("{field}:")))
        .unwrap_or(1);
    let field_name = field.unwrap_or("depends_on");
    let depends_on = match crate::workgraph::deps::parse_dependencies(value) {
        Ok(deps) => deps.into_iter().map(|dep| dep.id).collect(),
        Err(error) => {
            report.issues.push(DocsLintIssue {
                file: rel.clone(),
                line: dependency_line,
                message: format!("task {id} {field_name}: {error}"),
            });
            return None;
        }
    };

    Some(TaskGraphRecord {
        file: rel,
        id,
        epic_id: optional_string(&data, "epic_id"),
        standalone_reason: optional_string(&data, "standalone_reason"),
        specs: string_list(&data, "specs"),
        depends_on,
        dependency_line,
    })
}

fn lint_task_graph_records(
    records: &[TaskGraphRecord],
    doc_graph: &DocGraph,
    report: &mut DocsLintReport,
) {
    let index = index_task_records(records, report);
    for record in records {
        if index.files_by_id.get(&record.id) != Some(&record.file) {
            continue;
        }
        lint_task_parent(record, doc_graph, report);
        lint_task_specs(record, doc_graph, report);
        lint_task_dependencies(record, &index.graph, report);
    }
    report_task_cycle(
        &index.graph,
        &index.files_by_id,
        &index.dependency_lines_by_id,
        report,
    );
}

fn index_task_records(records: &[TaskGraphRecord], report: &mut DocsLintReport) -> TaskGraphIndex {
    let mut graph = BTreeMap::new();
    let mut files_by_id: BTreeMap<String, PathBuf> = BTreeMap::new();
    let mut dependency_lines_by_id = BTreeMap::new();
    for record in records {
        if let Some(first) = files_by_id.get(&record.id) {
            report.issues.push(DocsLintIssue {
                file: record.file.clone(),
                line: 1,
                message: format!(
                    "duplicate task id {} also appears in {}",
                    record.id,
                    first.display()
                ),
            });
            continue;
        }
        files_by_id.insert(record.id.clone(), record.file.clone());
        dependency_lines_by_id.insert(record.id.clone(), record.dependency_line);
        graph.insert(record.id.clone(), record.depends_on.clone());
    }
    TaskGraphIndex {
        graph,
        files_by_id,
        dependency_lines_by_id,
    }
}

fn lint_task_parent(record: &TaskGraphRecord, doc_graph: &DocGraph, report: &mut DocsLintReport) {
    if let Some(epic_id) = record.epic_id.as_deref() {
        if doc_graph.epics.is_none() && is_valid_epic_format_id(epic_id) {
            report.unchecked(EPICS_LAYER, epic_id);
        }
        if !is_valid_epic_format_id(epic_id)
            || doc_graph
                .epics
                .as_ref()
                .is_some_and(|ids| !ids.contains(epic_id))
        {
            report.issues.push(DocsLintIssue {
                file: record.file.clone(),
                line: 1,
                message: format!(
                    "task {} references epic {epic_id}, but no matching epic exists",
                    record.id
                ),
            });
        }
    }
    if let Some(warning) = standalone_reason_problem(
        record.epic_id.is_some(),
        record.standalone_reason.as_deref().unwrap_or_default(),
    ) {
        match report.presentation {
            Presentation::Required => report.issues.push(DocsLintIssue {
                file: record.file.clone(),
                line: 1,
                message: warning.to_string(),
            }),
            Presentation::Advisory => {
                let path = crate::portable_path::slashed(&record.file);
                let display = crate::git::display_key(&path);
                report
                    .warnings
                    .push(warning.finding(Path::new(&display)).prefixed(&display));
            }
        }
    }
}

fn lint_task_specs(record: &TaskGraphRecord, doc_graph: &DocGraph, report: &mut DocsLintReport) {
    if doc_graph.specs.is_none() {
        for spec_id in record.specs.iter().filter(|id| is_valid_spec_format_id(id)) {
            report.unchecked(SPECS_LAYER, spec_id);
        }
    }
    if let Some(spec_ids) = &doc_graph.specs {
        for spec_id in &record.specs {
            if !is_valid_spec_format_id(spec_id) || !spec_ids.contains(spec_id) {
                report.issues.push(DocsLintIssue {
                    file: record.file.clone(),
                    line: 1,
                    message: format!(
                        "task {} references missing specification {spec_id}",
                        record.id
                    ),
                });
            }
        }
    }
}

fn lint_task_dependencies(
    record: &TaskGraphRecord,
    graph: &BTreeMap<String, Vec<String>>,
    report: &mut DocsLintReport,
) {
    let mut seen = BTreeSet::new();
    for dependency in &record.depends_on {
        let message = if !seen.insert(dependency) {
            Some(format!(
                "task {} repeats dependency {dependency}",
                record.id
            ))
        } else if dependency == &record.id {
            Some(format!("task {} depends on itself", record.id))
        } else if !graph.contains_key(dependency) {
            Some(format!(
                "task {} depends on {dependency}, but no task with that id exists",
                record.id
            ))
        } else {
            None
        };
        if let Some(message) = message {
            report.issues.push(DocsLintIssue {
                file: record.file.clone(),
                line: record.dependency_line,
                message,
            });
        }
    }
}

fn report_task_cycle(
    graph: &BTreeMap<String, Vec<String>>,
    files_by_id: &BTreeMap<String, PathBuf>,
    dependency_lines_by_id: &BTreeMap<String, usize>,
    report: &mut DocsLintReport,
) {
    if let Some(cycle) = find_task_cycle(graph) {
        let first = cycle.first().expect("cycle is nonempty");
        report.issues.push(DocsLintIssue {
            file: files_by_id
                .get(first)
                .cloned()
                .unwrap_or_else(|| PathBuf::from("project-management/tasks")),
            line: dependency_lines_by_id.get(first).copied().unwrap_or(1),
            message: format!("task dependency cycle: {}", cycle.join(" -> ")),
        });
    }
}

fn find_task_cycle(graph: &BTreeMap<String, Vec<String>>) -> Option<Vec<String>> {
    let mut finished = BTreeSet::new();

    for root in graph.keys() {
        if finished.contains(root) {
            continue;
        }
        let mut stack = vec![(
            root.clone(),
            graph.get(root).cloned().unwrap_or_default().into_iter(),
        )];
        let mut path = vec![root.clone()];
        let mut positions = BTreeMap::from([(root.clone(), 0_usize)]);

        while let Some((node, dependencies)) = stack.last_mut() {
            let Some(dependency) = dependencies.next() else {
                let completed = node.clone();
                stack.pop();
                path.pop();
                positions.remove(&completed);
                finished.insert(completed);
                continue;
            };
            if !graph.contains_key(&dependency) || dependency == *node {
                continue; // dangling/self edges receive their own diagnostics
            }
            if let Some(start) = positions.get(&dependency).copied() {
                let mut cycle = path[start..].to_vec();
                cycle.push(dependency);
                return Some(cycle);
            }
            if finished.contains(&dependency) {
                continue;
            }
            positions.insert(dependency.clone(), path.len());
            path.push(dependency.clone());
            stack.push((
                dependency.clone(),
                graph
                    .get(&dependency)
                    .cloned()
                    .unwrap_or_default()
                    .into_iter(),
            ));
        }
    }

    None
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// `ADR-0001-stack-choice` → `ADR-0001` (the id portion of a stem).
fn adr_id_prefix(stem: &str) -> Option<String> {
    let rest = stem.strip_prefix("ADR-")?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return None;
    }
    Some(format!("ADR-{digits}"))
}

/// Markdown files named `ADR-*` in a directory, sorted.
fn adr_files(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    Ok(md_files(dir)?
        .into_iter()
        .filter(|p| adr_filename(p))
        .collect())
}

fn adr_filename(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.as_encoded_bytes().starts_with(b"ADR-"))
}

/// All `.md` files directly in a directory, sorted.
fn md_files(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    if crate::absence::proven_absent(dir)? {
        return Ok(paths);
    }
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.extension().is_some_and(|ext| ext == "md") {
            paths.push(path);
        }
    }
    crate::ids::sort_id_paths(&mut paths);
    Ok(paths)
}
fn inventory_files(
    result: std::io::Result<Vec<PathBuf>>,
    path: &Path,
    report: &mut DocsLintReport,
) -> Vec<PathBuf> {
    match result {
        Ok(files) => files,
        Err(error) => {
            report.issues.push(DocsLintIssue {
                file: path.to_path_buf(),
                line: 1,
                message: format!("cannot read document inventory: {error}"),
            });
            Vec::new()
        }
    }
}

/// 1-based line number of the first line containing `needle`.
fn find_line(content: &[u8], needle: &str) -> Option<usize> {
    let text = String::from_utf8_lossy(content);
    text.lines().position(|l| l.contains(needle)).map(|i| i + 1)
}

fn string_list(
    data: &std::collections::HashMap<String, serde_yaml::Value>,
    key: &str,
) -> Vec<String> {
    match data.get(key) {
        Some(serde_yaml::Value::Sequence(seq)) => seq
            .iter()
            .filter_map(|v| v.as_str().map(ToString::to_string))
            .collect(),
        _ => Vec::new(),
    }
}

fn optional_string(
    data: &std::collections::HashMap<String, serde_yaml::Value>,
    key: &str,
) -> Option<String> {
    let value = get_string_field(data, key);
    (!value.is_empty()).then_some(value)
}

fn stable_record_id(
    data: &std::collections::HashMap<String, serde_yaml::Value>,
    valid: impl Fn(&str) -> bool,
) -> String {
    let id = get_string_field(data, "id");
    if valid(&id) {
        return id;
    }
    let alias = get_string_field(data, "format_id");
    if valid(&alias) {
        alias
    } else {
        String::new()
    }
}

fn cannot_read(report: &mut DocsLintReport, path: &Path, error: impl std::fmt::Display) {
    report.issues.push(DocsLintIssue {
        file: path.to_path_buf(),
        line: 1,
        message: format!("cannot read document: {error}"),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, rel: &str, content: &str) {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    fn capability_block(id: &str, status: &str, epics: &str, adrs: &str, verified: &str) -> String {
        format!(
            "## {id} — thing\n\n```yaml\nid: {id}\nname: thing\narea: engine\nstatus: {status}\nverified_by: {verified}\nepics: {epics}\nadrs: {adrs}\n```\n\nProse.\n"
        )
    }

    fn adr(root: &Path, file: &str, id: &str, status: &str, superseded_by: &str) {
        write(
            root,
            &format!("docs/decisions/{file}"),
            &format!(
                "---\nid: {id}\ntitle: t\ndate: 2026-06-11\nstatus: {status}\nsuperseded_by: {superseded_by}\n---\n\n# {id}\n"
            ),
        );
    }

    fn epic_file(root: &Path, format_id: &str, caps: &str, adrs: &str) {
        write(
            root,
            &format!("project-management/epics/{format_id}.md"),
            &format!(
                "---\nid: {format_id}\ntitle: epic\ncapabilities: {caps}\nadrs: {adrs}\n---\n\n## Intent\n"
            ),
        );
    }

    /// Nested (dogfood) layout: `epics/EPC-001/EPC-001.md`.
    fn nested_epic_file(root: &Path, format_id: &str, caps: &str, adrs: &str) {
        write(
            root,
            &format!("project-management/epics/{format_id}/{format_id}.md"),
            &format!(
                "---\nid: {format_id}\ntitle: epic\ncapabilities: {caps}\nadrs: {adrs}\n---\n\n## Intent\n"
            ),
        );
    }

    fn task_file(root: &Path, format_id: &str, dependencies: &str) {
        write(
            root,
            &format!("project-management/tasks/{format_id}.md"),
            &format!(
                "---\nid: {format_id}\nformat_id: {format_id}\nepic_id: EPC-001\ntitle: task\nstatus: todo\nwork_type: feat\ndepends_on: {dependencies}\ncreated: 2026-07-25\n---\n\n## Acceptance Criteria\n"
            ),
        );
    }

    /// A repo where every reference resolves: clean lint.
    fn clean_repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(
            root,
            "docs/capabilities.md",
            &format!(
                "# caps\n\n{}",
                capability_block(
                    "CAP-001",
                    "shipped",
                    "[EPC-001]",
                    "[ADR-0001]",
                    "[gate-core]"
                )
            ),
        );
        adr(
            root,
            "ADR-0001-stack-choice.md",
            "ADR-0001",
            "accepted",
            "null",
        );
        epic_file(root, "EPC-001", "[CAP-001]", "[ADR-0001]");
        dir
    }

    #[test]
    fn duplicate_capability_ids_are_loud() {
        let dir = clean_repo();
        let path = dir.path().join("docs/capabilities.md");
        let mut registry = std::fs::read_to_string(&path).unwrap();
        registry.push_str(&capability_block(
            "CAP-001",
            "building",
            "[EPC-001]",
            "[ADR-0001]",
            "[]",
        ));
        std::fs::write(path, registry).unwrap();
        let report = lint_docs(dir.path());
        assert!(report
            .issues
            .iter()
            .any(|issue| issue.message == "CAP-001: duplicate capability id"));
    }

    /// TSK-422 AC-8: a task, epic or ADR record that cites a coordination
    /// ledger id is flagged; the placeholder forms the plans use are not.
    #[test]
    fn a_record_citing_a_ledger_id_warns() {
        for (planted, rel) in [
            ("FU-001", "docs/decisions/ADR-0001-stack-choice.md"),
            ("LN-002", "project-management/epics/EPC-001.md"),
            ("WS-003", "project-management/tasks/TSK-001.md"),
        ] {
            let dir = clean_repo();
            let path = dir.path().join(rel);
            let mut text = std::fs::read_to_string(&path)
                .unwrap_or_else(|_| "---\nid: TSK-001\ntitle: t\nstatus: todo\n---\n".to_string());
            text.push_str("\nSee ");
            text.push_str(planted);
            text.push_str(" for the open question.\n");
            write(dir.path(), rel, &text);
            let report = lint_docs(dir.path());
            assert!(
                report
                    .warnings
                    .iter()
                    .any(|warning| warning.text.contains(planted)),
                "{rel}: {:?}",
                report.warnings
            );
            assert!(!report
                .issues
                .iter()
                .any(|issue| issue.message.contains(planted)));
        }
        for clean in ["FU-NNN", "LN-NNN", "WS-NNN-<slug>", "XFU-001", "FU-01"] {
            assert_eq!(
                ledger_citation(&format!("cite {clean} here")),
                None,
                "{clean}"
            );
        }
        assert_eq!(ledger_citation("(FU-012)").as_deref(), Some("FU-012"));
    }

    /// The separate ledger-citation pass as it ran before TSK-1516 folded it
    /// into the record reads, kept here verbatim (listings re-sorted by
    /// `compare_id_paths`, as they were then) as the reference the folded
    /// scan must match.
    fn base_ledger_citations(repo_root: &Path) -> Vec<DocsLintIssue> {
        let sorted = |mut files: Vec<PathBuf>| {
            files.sort_by(|a, b| crate::ids::compare_id_paths(a, b));
            files
        };
        let pm = repo_root.join("project-management");
        let mut files: Vec<PathBuf> = Vec::new();
        files.extend(sorted(
            crate::workgraph::layout::task_record_files(&pm).unwrap_or_default(),
        ));
        files.extend(sorted(
            crate::workgraph::layout::epic_record_files(&pm).unwrap_or_default(),
        ));
        files.extend(sorted(
            adr_files(&repo_root.join("docs/decisions")).unwrap_or_default(),
        ));
        let mut issues = Vec::new();
        for path in files {
            let Ok(content) = std::fs::read_to_string(&path) else {
                continue;
            };
            for (index, line) in content.lines().enumerate() {
                if let Some(id) = ledger_citation(line) {
                    issues.push(DocsLintIssue {
                        file: path.strip_prefix(repo_root).unwrap_or(&path).to_path_buf(),
                        line: index + 1,
                        message: format!(
                            "cites the coordination ledger id {id}; records never cite FU, LN or WS ids, which are local to one clone (ADR-0086): name the task, pull request or commit instead"
                        ),
                    });
                    break;
                }
            }
        }
        issues
    }

    /// The AC-1 fixture: a clean repository plus a task, an epic and an
    /// ADR that each cite a ledger id, and the edge cases the scan handles.
    fn citation_fixture() -> tempfile::TempDir {
        let dir = clean_repo();
        let root = dir.path();
        // Twelve lines of front matter and body, then a blank line, so the
        // first appended line is line 14.
        let task = |id: &str, depends_on: &str, tail: &str| {
            format!(
                "---\nid: {id}\nformat_id: {id}\nepic_id: EPC-001\ntitle: task\nstatus: todo\nwork_type: feat\ndepends_on: {depends_on}\ncreated: 2026-07-25\n---\n\n## Acceptance Criteria\n\n{tail}"
            )
        };
        // Epic-local and flat task paths together, ids on both sides of 999.
        write(
            root,
            "project-management/epics/EPC-002/tasks/TSK-997.md",
            &task("TSK-997", "[]", "Cites FU-010.\n"),
        );
        write(
            root,
            "project-management/epics/EPC-002/tasks/TSK-1001.md",
            &task("TSK-1001", "[]", "Cites FU-011.\n"),
        );
        // Several citations on different lines: only the first is reported.
        write(
            root,
            "project-management/tasks/TSK-998.md",
            &task("TSK-998", "[]", "See WS-001 first.\nAnd FU-099 later.\n"),
        );
        // Another finding beside its citation: a dangling dependency.
        write(
            root,
            "project-management/tasks/TSK-1000.md",
            &task("TSK-1000", "[TSK-5000]", "Cites FU-012.\n"),
        );
        // Front matter that does not parse: both findings stay.
        write(
            root,
            "project-management/tasks/TSK-1002.md",
            "no front matter here\nsee LN-004\n",
        );
        // Not UTF-8: a parse finding, no ledger finding.
        let mut bytes = task("TSK-1003", "[]", "Cites FU-013.\n").into_bytes();
        bytes.extend_from_slice(b"\xff\xfe\n");
        std::fs::write(root.join("project-management/tasks/TSK-1003.md"), bytes).unwrap();
        let mut epic =
            std::fs::read_to_string(root.join("project-management/epics/EPC-001.md")).unwrap();
        epic.push_str("\nTracked in LN-002.\n");
        write(root, "project-management/epics/EPC-001.md", &epic);
        let adr_path = "docs/decisions/ADR-0001-stack-choice.md";
        let mut adr_text = std::fs::read_to_string(root.join(adr_path)).unwrap();
        adr_text.push_str("\nFrom WS-003.\n");
        write(root, adr_path, &adr_text);
        dir
    }

    /// TSK-1516 AC-1: folding the ledger scan into the ADR, epic and task
    /// reads keeps every ledger finding, its line and message, its place
    /// after every other finding, and the task, epic, ADR order, on a
    /// fixture that holds each case the separate pass handled.
    #[test]
    fn folded_ledger_findings_equal_the_separate_pass() {
        let dir = citation_fixture();
        let root = dir.path();
        let report = lint_graph(root, Presentation::Required);
        let shown: Vec<String> = report.issues.iter().map(ToString::to_string).collect();
        let is_ledger = |issue: &DocsLintIssue| issue.message.contains("coordination ledger id");

        // The ledger findings are the report's tail, equal to the separate
        // pass's findings in content and order.
        let base = base_ledger_citations(root);
        let tail = &report.issues[report.issues.len() - base.len()..];
        let as_tuples = |issues: &[DocsLintIssue]| -> Vec<(PathBuf, usize, String)> {
            issues
                .iter()
                .map(|issue| (issue.file.clone(), issue.line, issue.message.clone()))
                .collect()
        };
        assert_eq!(as_tuples(tail), as_tuples(&base), "{shown:#?}");
        assert!(
            !report.issues[..report.issues.len() - base.len()]
                .iter()
                .any(is_ledger),
            "{shown:#?}"
        );

        // The exact findings: tasks (epic-local before flat, by number),
        // then epics, then ADRs.
        let cited: Vec<(String, usize, String)> = tail
            .iter()
            .map(|issue| {
                (
                    crate::portable_path::slashed(&issue.file),
                    issue.line,
                    ledger_citation(&issue.message).unwrap(),
                )
            })
            .collect();
        let expected = [
            (
                "project-management/epics/EPC-002/tasks/TSK-997.md",
                14,
                "FU-010",
            ),
            (
                "project-management/epics/EPC-002/tasks/TSK-1001.md",
                14,
                "FU-011",
            ),
            ("project-management/tasks/TSK-998.md", 14, "WS-001"),
            ("project-management/tasks/TSK-1000.md", 14, "FU-012"),
            ("project-management/tasks/TSK-1002.md", 2, "LN-004"),
            ("project-management/epics/EPC-001.md", 10, "LN-002"),
            ("docs/decisions/ADR-0001-stack-choice.md", 11, "WS-003"),
        ]
        .map(|(file, line, id)| (file.to_string(), line, id.to_string()));
        assert_eq!(cited, expected, "{shown:#?}");

        // The other findings are still there, before the ledger findings.
        let finding_for = |file: &str| {
            report.issues[..report.issues.len() - base.len()]
                .iter()
                .any(|issue| crate::git::display_path(&issue.file).ends_with(file))
        };
        assert!(finding_for("TSK-1002.md"), "{shown:#?}");
        assert!(finding_for("TSK-1003.md"), "{shown:#?}");
        assert!(
            shown.iter().any(|line| line.contains("TSK-5000")),
            "{shown:#?}"
        );
        assert!(!report.is_clean());
    }

    #[test]
    fn clean_graph_lints_clean() {
        let dir = clean_repo();
        let report = lint_docs(dir.path());
        assert!(report.is_clean(), "issues: {:?}", report.issues);
    }

    #[test]
    fn dangling_capability_epic_ref_fails_with_file_line() {
        let dir = clean_repo();
        // CAP-002 references an epic that has no file.
        let registry = std::fs::read_to_string(dir.path().join("docs/capabilities.md")).unwrap();
        write(
            dir.path(),
            "docs/capabilities.md",
            &format!(
                "{registry}\n{}",
                capability_block("CAP-002", "building", "[EPC-999]", "[]", "[]")
            ),
        );

        let report = lint_docs(dir.path());
        assert!(!report.is_clean());
        let issue = report
            .issues
            .iter()
            .find(|i| i.message.contains("EPC-999"))
            .expect("dangling epic ref reported");
        assert_eq!(issue.file, PathBuf::from("docs/capabilities.md"));
        assert!(issue.line > 1, "line should point at the entry: {issue}");
        let rendered = issue.to_string();
        assert!(
            rendered.starts_with("docs/capabilities.md:"),
            "file:line format: {rendered}"
        );
        assert!(rendered.contains("project-management/epics/EPC-999.md"));
    }

    #[test]
    fn nested_epic_layout_resolves_from_capability() {
        // The canonical dogfood layout gives each epic its own directory:
        // epics/EPC-001/EPC-001.md, so tasks/ and specs live alongside it.
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(
            root,
            "docs/capabilities.md",
            &format!(
                "# caps\n\n{}",
                capability_block(
                    "CAP-001",
                    "shipped",
                    "[EPC-001]",
                    "[ADR-0001]",
                    "[gate-core]"
                )
            ),
        );
        adr(
            root,
            "ADR-0001-stack-choice.md",
            "ADR-0001",
            "accepted",
            "null",
        );
        nested_epic_file(root, "EPC-001", "[CAP-001]", "[ADR-0001]");
        // A sibling task file inside the epic dir must NOT be treated as an epic.
        write(
            root,
            "project-management/epics/EPC-001/tasks/TSK-001-001.md",
            "---\nid: TSK-001-001\nformat_id: TSK-001-001\nepic_id: EPC-001\ntitle: task\nstatus: todo\nwork_type: feat\ndepends_on: []\ncreated: 2026-07-25\n---\n",
        );

        let report = lint_docs(root);
        assert!(
            report.is_clean(),
            "nested epic must resolve; issues: {:?}",
            report.issues
        );
    }

    #[test]
    fn nested_epic_backrefs_are_linted() {
        // Proves lint_epics actually reads the nested epic file, not just flat.
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(
            root,
            "docs/capabilities.md",
            &format!(
                "# caps\n\n{}",
                capability_block("CAP-001", "building", "[EPC-001]", "[]", "[]")
            ),
        );
        nested_epic_file(root, "EPC-001", "[CAP-404]", "[]");

        let report = lint_docs(root);
        assert!(
            report.issues.iter().any(|i| i.message.contains("CAP-404")
                && i.file.as_path() == Path::new("project-management/epics/EPC-001/EPC-001.md")),
            "nested epic back-ref must be linted; issues: {:?}",
            report.issues
        );
    }

    #[test]
    fn missing_epic_backlink_warns() {
        let dir = clean_repo();
        epic_file(dir.path(), "EPC-001", "[]", "[ADR-0001]");

        let report = lint_docs(dir.path());
        assert!(report.is_clean(), "{:?}", report.issues);
        assert!(report.warnings.iter().any(|warning| {
            warning.text.contains("CAP-001 links EPC-001")
                && warning.text.contains("does not link back")
        }));
    }

    #[test]
    fn missing_capability_backlink_warns() {
        let dir = clean_repo();
        let registry = std::fs::read_to_string(dir.path().join("docs/capabilities.md")).unwrap();
        std::fs::write(
            dir.path().join("docs/capabilities.md"),
            registry.replace("epics: [EPC-001]", "epics: []"),
        )
        .unwrap();

        let report = lint_docs(dir.path());
        assert!(report.is_clean(), "{:?}", report.issues);
        assert!(report.warnings.iter().any(|warning| {
            warning.text.contains("EPC-001 links CAP-001")
                && warning.text.contains("does not link back")
        }));
    }

    #[test]
    fn reciprocal_links_use_the_stable_format_id_for_legacy_epics() {
        let dir = clean_repo();
        let path = dir.path().join("project-management/epics/EPC-001.md");
        let epic = std::fs::read_to_string(&path).unwrap();
        std::fs::write(
            path,
            epic.replace("id: EPC-001", "id: epic-01a\nformat_id: EPC-001"),
        )
        .unwrap();

        let report = lint_docs(dir.path());
        assert!(
            report.is_clean(),
            "stable reciprocal identity should remain clean: {:?}",
            report.issues
        );
    }

    #[test]
    fn flat_and_nested_epic_layouts_coexist() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(
            root,
            "docs/capabilities.md",
            &format!(
                "# caps\n\n{}\n{}",
                capability_block("CAP-001", "building", "[EPC-001]", "[]", "[]"),
                capability_block("CAP-002", "building", "[EPC-002]", "[]", "[]"),
            ),
        );
        epic_file(root, "EPC-001", "[CAP-001]", "[]"); // flat
        nested_epic_file(root, "EPC-002", "[CAP-002]", "[]"); // nested

        let report = lint_docs(root);
        assert!(
            report.is_clean(),
            "both epic layouts must resolve; issues: {:?}",
            report.issues
        );
    }

    #[test]
    fn dangling_capability_adr_ref_fails() {
        let dir = clean_repo();
        write(
            dir.path(),
            "docs/capabilities.md",
            &format!(
                "# caps\n\n{}",
                capability_block("CAP-001", "building", "[EPC-001]", "[ADR-0404]", "[]")
            ),
        );
        // Keep the epic back-ref resolvable.
        epic_file(dir.path(), "EPC-001", "[CAP-001]", "[ADR-0001]");

        let report = lint_docs(dir.path());
        assert!(report
            .issues
            .iter()
            .any(|i| i.message.contains("ADR-0404") && i.message.contains("docs/decisions")));
    }

    #[test]
    fn superseded_adr_without_superseded_by_fails() {
        let dir = clean_repo();
        adr(
            dir.path(),
            "ADR-0002-old-way.md",
            "ADR-0002",
            "superseded",
            "null",
        );

        let report = lint_docs(dir.path());
        assert!(!report.is_clean());
        let issue = report
            .issues
            .iter()
            .find(|i| i.message.contains("superseded_by"))
            .expect("missing superseded_by reported");
        assert_eq!(
            issue.file,
            PathBuf::from("docs/decisions/ADR-0002-old-way.md")
        );
        assert!(issue.line > 1, "should point at the status line: {issue}");
    }

    #[test]
    fn superseded_adr_with_superseded_by_passes() {
        let dir = clean_repo();
        adr(
            dir.path(),
            "ADR-0002-old-way.md",
            "ADR-0002",
            "superseded",
            "ADR-0003",
        );
        adr(
            dir.path(),
            "ADR-0003-new-way.md",
            "ADR-0003",
            "accepted",
            "null",
        );

        let report = lint_docs(dir.path());
        assert!(report.is_clean(), "issues: {:?}", report.issues);
    }

    #[test]
    fn illegal_adr_status_fails() {
        let dir = clean_repo();
        adr(
            dir.path(),
            "ADR-0002-bad.md",
            "ADR-0002",
            "rejected",
            "null",
        );

        let report = lint_docs(dir.path());
        assert!(report.issues.iter().any(|i| i.message.contains("rejected")
            && i.message.contains("proposed, accepted, superseded")));
    }

    #[test]
    fn shipped_capability_with_empty_verified_by_fails() {
        let dir = clean_repo();
        write(
            dir.path(),
            "docs/capabilities.md",
            &format!(
                "# caps\n\n{}",
                capability_block("CAP-001", "shipped", "[EPC-001]", "[ADR-0001]", "[]")
            ),
        );
        epic_file(dir.path(), "EPC-001", "[CAP-001]", "[ADR-0001]");

        let report = lint_docs(dir.path());
        assert!(report
            .issues
            .iter()
            .any(|i| i.message.contains("verified_by")));
    }

    #[test]
    fn illegal_capability_status_fails() {
        let dir = clean_repo();
        write(
            dir.path(),
            "docs/capabilities.md",
            &format!(
                "# caps\n\n{}",
                capability_block("CAP-001", "wip", "[EPC-001]", "[]", "[]")
            ),
        );
        epic_file(dir.path(), "EPC-001", "[CAP-001]", "[ADR-0001]");

        let report = lint_docs(dir.path());
        assert!(report.issues.iter().any(|i| i.message.contains("\"wip\"")));
    }

    #[test]
    fn epic_with_dangling_capability_back_ref_fails() {
        let dir = clean_repo();
        epic_file(dir.path(), "EPC-002", "[CAP-404]", "[]");

        let report = lint_docs(dir.path());
        let issue = report
            .issues
            .iter()
            .find(|i| i.message.contains("CAP-404"))
            .expect("dangling back-ref reported");
        assert_eq!(
            issue.file,
            PathBuf::from("project-management/epics/EPC-002.md")
        );
    }

    #[test]
    fn epic_with_dangling_adr_ref_fails() {
        let dir = clean_repo();
        epic_file(dir.path(), "EPC-002", "[]", "[ADR-0777]");

        let report = lint_docs(dir.path());
        assert!(report.issues.iter().any(|i| i.message.contains("ADR-0777")));
    }

    /// TSK-1286: an epic's `parent_line` must name the line of an epic that
    /// exists; the line of an existing epic is clean.
    #[test]
    fn epic_parent_line_must_name_an_existing_epic() {
        for (line, dangling) in [
            ("integration/EPC-001-outcome", false),
            ("integration/EPC-777-missing", true),
        ] {
            let dir = clean_repo();
            write(
                dir.path(),
                "project-management/epics/EPC-002.md",
                &format!(
                    "---\nid: EPC-002\ntitle: epic\ncapabilities: []\nadrs: []\nparent_line: {line}\n---\n\n## Intent\n"
                ),
            );
            let report = lint_docs(dir.path());
            let found = report.issues.iter().find(|issue| {
                issue.message.contains("parent_line") && issue.message.contains("EPC-777")
            });
            assert_eq!(found.is_some(), dangling, "{line}: {:?}", report.issues);
            if let Some(issue) = found {
                assert_eq!(issue.line, 6, "{issue:?}");
            }
        }
    }

    /// A project whose `.codeflow/project.toml` records `tier`.
    fn at_tier(tier: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            ".codeflow/project.toml",
            &format!(
                "schema_version = 1\ntier = \"{tier}\"\nscaffold_version = \"3.0.0\"\n\
                 stack = \"rust\"\nareas = []\npolicy_armed = true\ngit_hooks = \"unwired\"\n\
                 permission_preset = \"default\"\n"
            ),
        );
        dir
    }

    #[test]
    fn absent_layers_a_project_never_installed_print_nothing() {
        // TSK-147: a note nobody can act on is noise. An unscaffolded tree
        // and a standard tier without project-management skip quietly.
        let bare = tempfile::tempdir().unwrap();
        let report = lint_docs(bare.path());
        assert!(report.is_clean());
        assert!(report.notes.is_empty(), "notes: {:?}", report.notes);

        let standard = at_tier("standard");
        write(standard.path(), "docs/capabilities.md", "# caps\n");
        std::fs::create_dir_all(standard.path().join("docs/decisions")).unwrap();
        let report = lint_docs(standard.path());
        assert!(report.is_clean(), "{:?}", report.issues);
        assert!(report.notes.is_empty(), "notes: {:?}", report.notes);
    }

    #[test]
    fn an_absent_layer_the_tier_installs_is_noted_with_its_step() {
        let standard = at_tier("standard");
        let report = lint_docs(standard.path());
        let texts: Vec<&str> = report.notes.iter().map(|n| n.text.as_str()).collect();
        assert_eq!(report.notes.len(), 2, "notes: {texts:?}");
        assert!(
            texts.iter().any(|t| t.contains("capabilities.md")),
            "{texts:?}"
        );
        assert!(texts.iter().any(|t| t.contains("decisions")), "{texts:?}");
        assert!(
            report
                .notes
                .iter()
                .all(|n| n.remedy.contains("codeflow update")),
            "{:?}",
            report.notes
        );

        // A fresh full tier has no records yet: nothing refers to the
        // record layers, so their absence is not noted.
        let full = at_tier("full");
        write(
            full.path(),
            "docs/capabilities.md",
            &format!(
                "# caps\n\n{}",
                capability_block("CAP-001", "building", "[]", "[]", "[]")
            ),
        );
        std::fs::create_dir_all(full.path().join("docs/decisions")).unwrap();
        assert!(lint_docs(full.path()).notes.is_empty());
        // A reference into an absent layer is noted with the step that
        // creates what it names.
        write(
            full.path(),
            "docs/capabilities.md",
            &format!(
                "# caps\n\n{}",
                capability_block("CAP-001", "building", "[EPC-001]", "[]", "[]")
            ),
        );
        let report = lint_docs(full.path());
        assert_eq!(report.notes.len(), 1, "notes: {:?}", report.notes);
        assert!(report.notes[0].text.contains("project-management/epics/"));
        assert!(report.notes[0].text.contains("EPC-001"));
        assert!(report.notes[0].remedy.contains("codeflow epic new"));
    }

    #[test]
    fn missing_pm_dir_skips_epic_resolution() {
        // Registry references an epic, but the PM tier is absent entirely:
        // skip with note, no error (tier-graceful).
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            "docs/capabilities.md",
            &format!(
                "# caps\n\n{}",
                capability_block("CAP-001", "building", "[EPC-001]", "[]", "[]")
            ),
        );

        let report = lint_docs(dir.path());
        assert!(report.is_clean(), "issues: {:?}", report.issues);
        assert!(report
            .notes
            .iter()
            .any(|n| n.text.contains("project-management")));
    }

    #[test]
    fn adr_id_prefix_extraction() {
        assert_eq!(
            adr_id_prefix("ADR-0001-stack-choice"),
            Some("ADR-0001".to_string())
        );
        assert_eq!(adr_id_prefix("ADR-0002"), Some("ADR-0002".to_string()));
        assert_eq!(adr_id_prefix("notes"), None);
        assert_eq!(adr_id_prefix("ADR-x"), None);
    }

    #[test]
    fn clean_task_dependency_graph_passes() {
        let dir = clean_repo();
        task_file(dir.path(), "TSK-001-001", "[]");
        task_file(dir.path(), "TSK-001-002", "[TSK-001-001]");
        task_file(dir.path(), "TSK-001-003", "[TSK-001-001, TSK-001-002]");

        let report = lint_docs(dir.path());
        assert!(report.is_clean(), "issues: {:?}", report.issues);
    }

    /// TSK-103 AC-10: a dependency is a bare id or `{id, kind, pin}`; the
    /// object form resolves and joins the cycle check like a bare id, and a
    /// malformed entry is reported.
    #[test]
    fn dependency_kinds_are_linted_like_bare_ids() {
        let dir = clean_repo();
        task_file(dir.path(), "TSK-001-001", "[]");
        task_file(dir.path(), "TSK-001-002", "[TSK-001-001]");
        task_file(
            dir.path(),
            "TSK-001-003",
            "[{id: TSK-001-001, kind: research, pin: 0123abcd}, {id: TSK-001-002, kind: decision}]",
        );
        let report = lint_docs(dir.path());
        assert!(report.is_clean(), "issues: {:?}", report.issues);

        task_file(
            dir.path(),
            "TSK-001-004",
            "[{id: TSK-001-404, kind: research, pin: 0123abcd}]",
        );
        task_file(dir.path(), "TSK-001-005", "[{id: TSK-001-001, kind: code}]");
        let report = lint_docs(dir.path());
        let messages: Vec<&str> = report
            .issues
            .iter()
            .map(|issue| issue.message.as_str())
            .collect();
        assert!(
            messages.iter().any(|m| m.contains("TSK-001-404")),
            "{messages:?}"
        );
        assert!(
            messages.iter().any(|m| m.contains("bare id")),
            "{messages:?}"
        );
    }

    #[test]
    fn nested_task_dependencies_are_linted() {
        let dir = clean_repo();
        task_file(dir.path(), "TSK-001-001", "[]");
        write(
            dir.path(),
            "project-management/epics/EPC-002/tasks/TSK-002-001.md",
            "---\nid: TSK-002-001\nformat_id: TSK-002-001\nepic_id: EPC-002\ntitle: nested task\nstatus: todo\nwork_type: feat\ndepends_on: [TSK-002-404]\ncreated: 2026-07-25\n---\n",
        );

        let report = lint_docs(dir.path());
        let issue = report
            .issues
            .iter()
            .find(|issue| issue.message.contains("TSK-002-404"))
            .expect("nested task dependency reported");
        assert_eq!(
            issue.file,
            PathBuf::from("project-management/epics/EPC-002/tasks/TSK-002-001.md")
        );
    }

    #[cfg(unix)]
    #[test]
    fn task_discovery_does_not_follow_symlinked_epic_directories() {
        use std::os::unix::fs::symlink;

        let dir = clean_repo();
        let external = tempfile::tempdir().unwrap();
        write(
            external.path(),
            "tasks/TSK-999-001.md",
            "---\nid: TSK-999-001\nformat_id: TSK-999-001\nepic_id: EPC-999\ntitle: external task\nstatus: todo\nwork_type: feat\ndepends_on: [TSK-999-404]\ncreated: 2026-07-25\n---\n",
        );
        let epics = dir.path().join("project-management/epics");
        std::fs::create_dir_all(&epics).unwrap();
        symlink(external.path(), epics.join("EPC-999")).unwrap();

        let report = lint_docs(dir.path());
        assert!(
            report
                .issues
                .iter()
                .all(|issue| !issue.message.contains("TSK-999")),
            "followed symlinked task directory: {:?}",
            report.issues
        );
    }

    #[cfg(unix)]
    #[test]
    fn task_discovery_does_not_follow_symlinked_flat_task_directory() {
        use std::os::unix::fs::symlink;

        let dir = clean_repo();
        let external = tempfile::tempdir().unwrap();
        write(
            external.path(),
            "TSK-999-001.md",
            "---\nid: TSK-999-001\nformat_id: TSK-999-001\nepic_id: EPC-999\ntitle: external task\nstatus: todo\nwork_type: feat\ndepends_on: [TSK-999-404]\ncreated: 2026-07-25\n---\n",
        );
        let project_management = dir.path().join("project-management");
        std::fs::create_dir_all(&project_management).unwrap();
        symlink(external.path(), project_management.join("tasks")).unwrap();

        let report = lint_docs(dir.path());
        assert!(
            report
                .issues
                .iter()
                .all(|issue| !issue.message.contains("TSK-999")),
            "followed symlinked flat task directory: {:?}",
            report.issues
        );
    }

    #[cfg(unix)]
    #[test]
    fn task_discovery_does_not_follow_symlinked_nested_task_directory() {
        use std::os::unix::fs::symlink;

        let dir = clean_repo();
        let external = tempfile::tempdir().unwrap();
        write(
            external.path(),
            "TSK-999-001.md",
            "---\nid: TSK-999-001\nformat_id: TSK-999-001\nepic_id: EPC-999\ntitle: external task\nstatus: todo\nwork_type: feat\ndepends_on: [TSK-999-404]\ncreated: 2026-07-25\n---\n",
        );
        let epic = dir.path().join("project-management/epics/EPC-999");
        std::fs::create_dir_all(&epic).unwrap();
        symlink(external.path(), epic.join("tasks")).unwrap();

        let report = lint_docs(dir.path());
        assert!(
            report
                .issues
                .iter()
                .all(|issue| !issue.message.contains("TSK-999")),
            "followed symlinked nested task directory: {:?}",
            report.issues
        );
    }

    #[test]
    fn legacy_task_dependencies_alias_passes() {
        let dir = clean_repo();
        write(
            dir.path(),
            "project-management/tasks/TSK-001-001.md",
            "---\nid: TSK-001-001\nformat_id: TSK-001-001\nepic_id: EPC-001\ntitle: task\nstatus: todo\nwork_type: feat\ndependencies: []\ncreated: 2026-07-25\n---\n",
        );

        let report = lint_docs(dir.path());
        assert!(report.is_clean(), "issues: {:?}", report.issues);
    }

    #[test]
    fn conflicting_dependency_spellings_fail() {
        let dir = clean_repo();
        write(
            dir.path(),
            "project-management/tasks/TSK-001-001.md",
            "---\nid: TSK-001-001\nformat_id: TSK-001-001\nepic_id: EPC-001\ntitle: task\nstatus: todo\nwork_type: feat\ndepends_on: []\ndependencies: []\ncreated: 2026-07-25\n---\n",
        );

        let report = lint_docs(dir.path());
        assert!(report
            .issues
            .iter()
            .any(|issue| issue.message.contains("both depends_on")));
    }

    #[test]
    fn malformed_task_dependencies_fail() {
        let dir = clean_repo();
        write(
            dir.path(),
            "project-management/tasks/TSK-001-001.md",
            "---\nid: TSK-001-001\nformat_id: TSK-001-001\nepic_id: EPC-001\ntitle: task\nstatus: todo\nwork_type: feat\ndepends_on: TSK-001-000\ncreated: 2026-07-25\n---\n",
        );

        let report = lint_docs(dir.path());
        assert!(report
            .issues
            .iter()
            .any(|issue| issue.message.contains("must be a YAML list")));
    }

    #[test]
    fn malformed_task_format_id_fails() {
        let dir = clean_repo();
        write(
            dir.path(),
            "project-management/tasks/not-a-task-id.md",
            "---\nid: not-a-task-id\nformat_id: not-a-task-id\nepic_id: EPC-001\ntitle: task\nstatus: todo\nwork_type: feat\ndepends_on: []\ncreated: 2026-07-25\n---\n",
        );

        let report = lint_docs(dir.path());
        let issue = report
            .issues
            .iter()
            .find(|issue| issue.message.contains("supported TSK-NNN"))
            .expect("malformed task format id reported");
        assert_eq!(
            issue.file,
            PathBuf::from("project-management/tasks/not-a-task-id.md")
        );
        assert_eq!(issue.line, 1);
    }

    #[test]
    fn task_identity_and_reference_errors_fail() {
        let dir = clean_repo();
        task_file(dir.path(), "TSK-001-001", "[TSK-001-001]");
        task_file(dir.path(), "TSK-001-002", "[TSK-001-404]");
        write(
            dir.path(),
            "project-management/tasks/wrong-name.md",
            "---\nid: TSK-001-003\nformat_id: TSK-001-003\nepic_id: EPC-001\ntitle: task\nstatus: todo\nwork_type: feat\ndepends_on: []\ncreated: 2026-07-25\n---\n",
        );
        write(
            dir.path(),
            "project-management/tasks/duplicate.md",
            "---\nid: TSK-001-003\nformat_id: TSK-001-003\nepic_id: EPC-001\ntitle: duplicate\nstatus: todo\nwork_type: feat\ndepends_on: []\ncreated: 2026-07-25\n---\n",
        );

        let report = lint_docs(dir.path());
        for marker in [
            "depends on itself",
            "no task with that id exists",
            "does not match filename",
            "duplicate task id",
        ] {
            assert!(
                report
                    .issues
                    .iter()
                    .any(|issue| issue.message.contains(marker)),
                "missing {marker}: {:?}",
                report.issues
            );
        }
    }

    #[test]
    fn self_dependency_is_not_duplicated_as_a_cycle() {
        let dir = clean_repo();
        task_file(dir.path(), "TSK-001-001", "[TSK-001-001]");

        let report = lint_docs(dir.path());
        assert_eq!(
            report
                .issues
                .iter()
                .filter(|issue| issue.message.contains("depends on itself"))
                .count(),
            1
        );
        assert!(report
            .issues
            .iter()
            .all(|issue| !issue.message.contains("task dependency cycle")));
    }

    #[test]
    fn task_dependency_cycle_fails_with_path() {
        let dir = clean_repo();
        write(
            dir.path(),
            "project-management/tasks/TSK-001-001.md",
            "---\nid: TSK-001-001\nformat_id: TSK-001-001\nepic_id: EPC-001\ntitle: task\nstatus: todo\nwork_type: feat\n\n\n\ndepends_on: [TSK-001-003]\ncreated: 2026-07-25\n---\n",
        );
        task_file(dir.path(), "TSK-001-002", "[TSK-001-001]");
        task_file(dir.path(), "TSK-001-003", "[TSK-001-002]");

        let report = lint_docs(dir.path());
        let issue = report
            .issues
            .iter()
            .find(|issue| issue.message.contains("task dependency cycle"))
            .expect("cycle reported");
        assert!(issue.message.matches("TSK-001-").count() >= 4);
        assert_eq!(issue.line, 11);
    }

    #[test]
    fn task_cycle_detector_matches_exhaustive_small_graph_oracle() {
        for node_count in 0..=4 {
            let nodes: Vec<String> = (0..node_count).map(|index| format!("T{index}")).collect();
            let possible_edges: Vec<(usize, usize)> = (0..node_count)
                .flat_map(|from| {
                    (0..node_count)
                        .filter(move |to| *to != from)
                        .map(move |to| (from, to))
                })
                .collect();
            for mask in 0_u64..(1_u64 << possible_edges.len()) {
                let mut graph: BTreeMap<String, Vec<String>> = nodes
                    .iter()
                    .cloned()
                    .map(|node| (node, Vec::new()))
                    .collect();
                for (bit, (from, to)) in possible_edges.iter().enumerate() {
                    if mask & (1_u64 << bit) != 0 {
                        graph
                            .get_mut(&nodes[*from])
                            .expect("node")
                            .push(nodes[*to].clone());
                    }
                }
                let detector_is_acyclic = find_task_cycle(&graph).is_none();
                let oracle_is_acyclic = has_topological_order(&nodes, &graph);
                assert_eq!(
                    detector_is_acyclic, oracle_is_acyclic,
                    "graph mismatch: {graph:?}"
                );
            }
        }
    }

    fn has_topological_order(nodes: &[String], graph: &BTreeMap<String, Vec<String>>) -> bool {
        fn visit(
            nodes: &[String],
            graph: &BTreeMap<String, Vec<String>>,
            order: &mut Vec<String>,
            used: &mut BTreeSet<String>,
        ) -> bool {
            if order.len() == nodes.len() {
                let positions: BTreeMap<&str, usize> = order
                    .iter()
                    .enumerate()
                    .map(|(index, node)| (node.as_str(), index))
                    .collect();
                return order.iter().all(|node| {
                    graph[node]
                        .iter()
                        .all(|dependency| positions[dependency.as_str()] < positions[node.as_str()])
                });
            }
            for node in nodes {
                if used.insert(node.clone()) {
                    order.push(node.clone());
                    if visit(nodes, graph, order, used) {
                        return true;
                    }
                    order.pop();
                    used.remove(node);
                }
            }
            false
        }

        visit(nodes, graph, &mut Vec::new(), &mut BTreeSet::new())
    }
}

#[cfg(all(test, unix))]
mod r22_regressions {
    use super::*;

    fn unreadable_layer(layer: &str, check: fn(&Path, &mut DocsLintReport)) {
        let dir = tempfile::tempdir().unwrap();
        let mut absent = DocsLintReport::default();
        check(dir.path(), &mut absent);
        assert!(absent.is_clean(), "{absent:?}");
        let path = dir.path().join(layer);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink("missing", &path).unwrap();
        let mut report = DocsLintReport::default();
        check(dir.path(), &mut report);
        assert!(!report.is_clean(), "{layer}: {report:?}");
    }
    fn graph(root: &Path, report: &mut DocsLintReport) {
        build_graph(root, report);
    }
    #[test]
    fn r22_graph_adrs() {
        unreadable_layer("docs/decisions", graph);
    }
    #[test]
    fn r22_graph_epics() {
        unreadable_layer("project-management/epics", graph);
    }
    #[test]
    fn r22_graph_specs() {
        unreadable_layer("project-management/specs", graph);
    }
    #[test]
    fn r22_lint_adrs() {
        unreadable_layer("docs/decisions", lint_adrs);
    }
    #[test]
    fn r22_lint_epics() {
        unreadable_layer("project-management/epics", |root, report| {
            let graph = build_graph(root, &mut DocsLintReport::default());
            lint_epics(root, &graph, report);
        });
    }
    #[test]
    fn r22_graph_capabilities() {
        unreadable_layer("docs/capabilities.md", graph);
    }
    #[test]
    fn r22_reciprocity_capabilities() {
        unreadable_layer("docs/capabilities.md", lint_capability_epic_reciprocity);
    }
    #[test]
    fn r22_doc_capabilities_dangling_ancestor_refuses() {
        let dir = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink("missing", dir.path().join("docs")).unwrap();
        for check in [graph, lint_capability_epic_reciprocity] {
            let mut report = DocsLintReport::default();
            check(dir.path(), &mut report);
            assert!(
                report
                    .issues
                    .iter()
                    .any(|issue| issue.file.ends_with("capabilities.md")),
                "{report:?}"
            );
        }
    }
    #[test]
    fn r22_adr_prefix_is_checked_as_bytes() {
        use std::os::unix::ffi::OsStrExt;
        let dir = tempfile::tempdir().unwrap();
        assert!(adr_files(dir.path()).unwrap().is_empty());
        let path = dir
            .path()
            .join(std::ffi::OsStr::from_bytes(b"ADR-0001-\xff.md"));
        assert!(adr_filename(&path));
        assert!(!adr_filename(&dir.path().join("other.md")));
        // Some filesystems and sandbox profiles cannot create non-UTF-8 names.
        // The exact-byte predicate above still runs on those hosts.
        if std::fs::write(&path, "bad ADR").is_ok() {
            assert_eq!(adr_files(dir.path()).unwrap(), vec![path]);
        }
    }
}
