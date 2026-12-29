//! YAML frontmatter validation for task, epic, and spec markdown files.
//!
//! Validates the machine-readable record half of v2's markdown truth
//! (charter D17): required fields, enum values, format-id shape (shared
//! with `workgraph::format_id`), template sentinels, and required body
//! sections (configurable so they track the shipped templates).
//!
//! v2 trim from v1: autorun cross-field checks, scope-policy/file-scope
//! claims, pathflow stage fields, auto-merge/raise-pr flags, area types,
//! and PII file-scope warnings died with their subsystems (charter §3.2,
//! D22).

pub mod docs;
mod own_date;
pub mod portal;

use std::collections::HashMap;
use std::path::Path;

use thiserror::Error;

use crate::remedy::Finding;
use crate::workgraph::lifecycle::{LifecycleProblem, Verdict};
use crate::workgraph::{
    is_canonical_task_format_id, is_stable_work_target, is_valid_epic_format_id,
    is_valid_spec_format_id, is_valid_task_format_id,
};

/// Errors from validation I/O and parsing.
#[derive(Debug, Error)]
pub enum ValidateError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("invalid frontmatter: {0}")]
    InvalidFrontmatter(String),

    #[error("yaml error: {0}")]
    Yaml(String),
}

/// A blocking validation error found in a markdown file.
#[derive(Debug, Clone)]
pub struct ValidationError {
    pub field: String,
    pub message: String,
}

impl std::fmt::Display for ValidationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.field.is_empty() {
            write!(f, "{}", self.message)
        } else {
            write!(f, "{}: {}", self.field, self.message)
        }
    }
}

/// A non-blocking validation warning, with the step that clears it; a
/// `{path}` in the remedy is the record's path.
#[derive(Debug, Clone)]
pub struct ValidationWarning {
    pub field: String,
    pub message: String,
    pub clearing: &'static crate::remedy::Clearing,
}

impl ValidationWarning {
    fn presentation(field: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            message: message.into(),
            clearing: &crate::remedy::DOCS_PRESENTATION,
        }
    }

    /// A `place` or `first` value `work next` does not read.
    fn order(field: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            message: message.into(),
            clearing: &crate::remedy::RECORD_SHAPE,
        }
    }

    /// The warning for the record at `path`, with its remedy filled in.
    #[must_use]
    pub fn finding(&self, path: &Path) -> crate::remedy::Finding {
        let display = path.display().to_string();
        crate::remedy::Finding::new(self.to_string(), self.clearing.with(&[("path", &display)]))
    }
}

#[derive(Clone, Copy, Debug, Default)]
enum Presentation {
    #[default]
    Required,
    Advisory,
}

impl Presentation {
    fn report(
        self,
        findings: impl IntoIterator<Item = ValidationWarning>,
        errors: &mut Vec<ValidationError>,
        warnings: &mut Vec<ValidationWarning>,
    ) {
        match self {
            Self::Required => errors.extend(findings.into_iter().map(|finding| ValidationError {
                field: finding.field,
                message: finding.message,
            })),
            Self::Advisory => warnings.extend(findings),
        }
    }
}

impl std::fmt::Display for ValidationWarning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.field.is_empty() {
            write!(f, "{}", self.message)
        } else {
            write!(f, "{}: {}", self.field, self.message)
        }
    }
}

/// Validation options.
///
/// Required body sections are configurable so validation tracks the
/// scaffold's templates rather than hardcoding ceremony.
#[derive(Debug, Clone)]
pub struct ValidateOptions {
    pub task_required_sections: Vec<String>,
    pub epic_required_sections: Vec<String>,
    pub spec_required_sections: Vec<String>,
}

/// Structural and referential findings for the complete durable workgraph.
#[derive(Debug, Default)]
pub struct WorkgraphValidationReport {
    pub checked_records: usize,
    pub issues: Vec<String>,
    /// Warnings, each with the step that clears it (R-80).
    pub warnings: Vec<crate::remedy::Finding>,
    /// Notes, each with the step that clears it (R-80).
    pub notes: Vec<crate::remedy::Finding>,
}

impl WorkgraphValidationReport {
    #[must_use]
    pub fn is_clean(&self) -> bool {
        self.issues.is_empty()
    }
}

/// Per-run cache shared across every record validated by [`validate_workgraph`]
/// or [`validate_task_with_cache`] so `.codeflow/project.toml` and
/// `git log --merges --format=%s HEAD` are read once per repository instead of
/// once per task file (TSK-1760).
#[derive(Default)]
pub struct ValidationCache {
    adoptions: HashMap<std::path::PathBuf, crate::workgraph::outcome::Adoption>,
    merge_sources: HashMap<std::path::PathBuf, Vec<String>>,
}

impl ValidationCache {
    fn adoption(&mut self, root: &Path) -> &crate::workgraph::outcome::Adoption {
        self.adoptions
            .entry(root.to_path_buf())
            .or_insert_with(|| crate::workgraph::outcome::Adoption::of(root))
    }
}

/// Validate every durable record and every relationship in one pass.
#[must_use]
pub fn validate_workgraph(repo_root: &Path) -> WorkgraphValidationReport {
    validate_graph(repo_root, Presentation::Required)
}

/// Validate the complete workgraph for `validate --docs`.
#[must_use]
pub fn validate_docs_workgraph(repo_root: &Path) -> WorkgraphValidationReport {
    validate_graph(repo_root, Presentation::Advisory)
}

fn validate_graph(repo_root: &Path, presentation: Presentation) -> WorkgraphValidationReport {
    let pm_root = repo_root.join("project-management");
    let opts = ValidateOptions::default();
    let mut report = WorkgraphValidationReport::default();
    let mut identities = HashMap::<String, String>::new();
    let mut cache = ValidationCache::default();

    let record_sets = [
        (
            crate::workgraph::layout::epic_record_files(&pm_root),
            validate_epic_frontmatter as RecordValidator,
            is_valid_epic_format_id as fn(&str) -> bool,
        ),
        (
            crate::workgraph::layout::spec_record_files(&pm_root),
            validate_spec_frontmatter,
            is_valid_spec_format_id,
        ),
        (
            crate::workgraph::layout::task_record_files(&pm_root),
            validate_task_frontmatter,
            is_valid_task_format_id,
        ),
    ];
    for (files, validator, valid_identity) in record_sets {
        let files = match files {
            Ok(files) => files,
            Err(error) => {
                report
                    .issues
                    .push(format!("cannot read work record inventory: {error}"));
                continue;
            }
        };
        for path in files {
            report.checked_records += 1;
            let relative = path.strip_prefix(repo_root).unwrap_or(&path);
            let display = crate::git::display_key(&crate::portable_path::slashed(relative));
            // One read and one parse serve the identity check and the
            // validator; a read or parse failure is the validator's error,
            // as when the validator read the record itself (TSK-1516).
            let parsed = std::fs::read(&path)
                .map_err(ValidateError::from)
                .and_then(|content| parse_frontmatter(&content));
            if let Ok((data, _)) = &parsed {
                if let Some(identity) = supported_identity(data, valid_identity) {
                    if let Some(first) = identities.get(&identity) {
                        report.issues.push(format!(
                            "duplicate work id {identity}: {first} and {display}"
                        ));
                    } else {
                        identities.insert(identity, display.clone());
                    }
                }
            }
            match parsed.map(|frontmatter| {
                validator(&path, &opts, frontmatter, Some(&mut cache), presentation)
            }) {
                Ok((errors, warnings)) => {
                    report.issues.extend(
                        errors
                            .into_iter()
                            .map(|error| format!("{display}: {error}")),
                    );
                    report.warnings.extend(
                        warnings
                            .iter()
                            .map(|warning| warning.finding(Path::new(&display)).prefixed(&display)),
                    );
                }
                Err(error) => report.issues.push(format!("{display}: {error}")),
            }
        }
    }

    let lifecycle = crate::workgraph::lifecycle::validate_lifecycle(repo_root);
    let (errors, warnings) = match presentation {
        Presentation::Advisory => docs_lifecycle_findings(lifecycle),
        Presentation::Required => (lifecycle.errors, lifecycle.warnings),
    };
    report.issues.extend(errors);
    report.warnings.extend(warnings);

    let docs = docs::lint_graph(repo_root, presentation);
    report
        .issues
        .extend(docs.issues.into_iter().map(|issue| issue.to_string()));
    report.notes = docs.notes;
    report.warnings.extend(docs.warnings);
    report.issues.sort_by(|a, b| crate::ids::compare_ids(a, b));
    report.issues.dedup();
    report.warnings.sort_by(crate::remedy::Finding::by_text);
    report.warnings.dedup();
    report
}

/// Apply the docs command's severity to a tree or range lifecycle judgment.
#[must_use]
pub fn docs_lifecycle_findings(verdict: Verdict) -> (Vec<String>, Vec<Finding>) {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    for finding in verdict.problems() {
        match (&finding.problem, &finding.path) {
            (LifecycleProblem::Shape(_), Some(path)) => warnings.push(Finding::new(
                finding.to_string(),
                crate::remedy::DOCS_PRESENTATION.with(&[("path", path)]),
            )),
            _ => errors.push(finding.to_string()),
        }
    }
    warnings.extend(verdict.warnings);
    errors.sort_by(|a, b| crate::ids::compare_ids(a, b));
    errors.dedup();
    (errors, warnings)
}

/// Validate an explicitly selected work record for `validate --docs`.
///
/// # Errors
///
/// Returns `ValidateError` on I/O or frontmatter parsing failures.
pub fn validate_doc_record(
    path: &Path,
    opts: &ValidateOptions,
    cache: &mut ValidationCache,
) -> Result<(Vec<ValidationError>, Vec<ValidationWarning>), ValidateError> {
    let name = path.file_name().unwrap_or_default().as_encoded_bytes();
    let validator: RecordValidator = if name.starts_with(b"TSK-") {
        validate_task_frontmatter
    } else if name.starts_with(b"EPC-") {
        validate_epic_frontmatter
    } else {
        validate_spec_frontmatter
    };
    let content = std::fs::read(path)?;
    Ok(validator(
        path,
        opts,
        parse_frontmatter(&content)?,
        Some(cache),
        Presentation::Advisory,
    ))
}

fn supported_identity(
    data: &HashMap<String, serde_yaml::Value>,
    valid: fn(&str) -> bool,
) -> Option<String> {
    let id = get_string_field(data, "id");
    if valid(&id) {
        return Some(id);
    }
    let alias = get_string_field(data, "format_id");
    valid(&alias).then_some(alias)
}

impl Default for ValidateOptions {
    fn default() -> Self {
        Self {
            task_required_sections: vec!["## Description".into(), "## Acceptance Criteria".into()],
            epic_required_sections: vec!["## Summary".into(), "## Acceptance Criteria".into()],
            spec_required_sections: vec![
                "## Summary".into(),
                "## Behavior".into(),
                "## Open questions".into(),
            ],
        }
    }
}

// ---------------------------------------------------------------------------
// Frontmatter parsing
// ---------------------------------------------------------------------------

/// A record's parsed front matter and the body after it, as
/// [`parse_frontmatter`] returns them.
type Frontmatter = (HashMap<String, serde_yaml::Value>, Vec<u8>);
type RecordValidator = fn(
    &Path,
    &ValidateOptions,
    Frontmatter,
    Option<&mut ValidationCache>,
    Presentation,
) -> (Vec<ValidationError>, Vec<ValidationWarning>);

/// Parse YAML frontmatter only, without allocating or returning the body.
///
/// The frontmatter must be enclosed between two `---` delimiter lines at
/// the start of the content.
///
/// # Errors
///
/// Returns `ValidateError::InvalidFrontmatter` if delimiters are missing
/// or the YAML is invalid.
pub fn parse_frontmatter_map(
    content: &[u8],
) -> Result<HashMap<String, serde_yaml::Value>, ValidateError> {
    let s = std::str::from_utf8(content).map_err(|error| {
        ValidateError::InvalidFrontmatter(format!("record is not valid UTF-8: {error}"))
    })?;

    // Strip BOM if present.
    let s = s.strip_prefix('\u{FEFF}').unwrap_or(s);

    if !s.starts_with("---") {
        return Err(ValidateError::InvalidFrontmatter(
            "missing opening delimiter".into(),
        ));
    }

    let (after_opener, closing) = frontmatter_bounds(s)?;
    let yaml_str = &after_opener[..closing];

    let data: HashMap<String, serde_yaml::Value> =
        serde_yaml::from_str(yaml_str).map_err(|e| ValidateError::Yaml(e.to_string()))?;

    if data.is_empty() {
        return Err(ValidateError::InvalidFrontmatter(
            "empty YAML content".into(),
        ));
    }

    Ok(data)
}

/// Parse YAML frontmatter from markdown content.
///
/// Returns the parsed YAML as a map and the remaining body content.
/// The frontmatter must be enclosed between two `---` delimiter lines at
/// the start of the content.
///
/// # Errors
///
/// Returns `ValidateError::InvalidFrontmatter` if delimiters are missing
/// or the YAML is invalid.
pub fn parse_frontmatter(
    content: &[u8],
) -> Result<(HashMap<String, serde_yaml::Value>, Vec<u8>), ValidateError> {
    let s = std::str::from_utf8(content).map_err(|error| {
        ValidateError::InvalidFrontmatter(format!("record is not valid UTF-8: {error}"))
    })?;

    // Strip BOM if present.
    let s = s.strip_prefix('\u{FEFF}').unwrap_or(s);

    if !s.starts_with("---") {
        return Err(ValidateError::InvalidFrontmatter(
            "missing opening delimiter".into(),
        ));
    }

    let (after_opener, closing) = frontmatter_bounds(s)?;
    let yaml_str = &after_opener[..closing];

    let body_start = &after_opener[closing..];
    let body = match body_start.find('\n') {
        Some(idx) => body_start.as_bytes()[idx + 1..].to_vec(),
        None => Vec::new(),
    };

    let data: HashMap<String, serde_yaml::Value> =
        serde_yaml::from_str(yaml_str).map_err(|e| ValidateError::Yaml(e.to_string()))?;

    if data.is_empty() {
        return Err(ValidateError::InvalidFrontmatter(
            "empty YAML content".into(),
        ));
    }

    Ok((data, body))
}

/// The text after the opening delimiter line and the offset of the closing
/// one in it, as [`parse_frontmatter`] reads them.
fn frontmatter_bounds(s: &str) -> Result<(&str, usize), ValidateError> {
    let after_opener = match s.find('\n') {
        Some(idx) => &s[idx + 1..],
        None => {
            return Err(ValidateError::InvalidFrontmatter(
                "no content after opening delimiter".into(),
            ));
        }
    };
    let closing = find_closing_delim(after_opener)
        .ok_or_else(|| ValidateError::InvalidFrontmatter("missing closing delimiter".into()))?;
    Ok((after_opener, closing))
}

/// The text [`parse_frontmatter`] would read as YAML in `content`, found
/// by the same delimiter rules; the whole text, without a byte order mark,
/// when it finds no frontmatter. A caller that cannot parse a file uses it
/// to tell what its YAML could say.
#[must_use]
pub fn frontmatter_scope(content: &str) -> &str {
    let s = content.strip_prefix('\u{FEFF}').unwrap_or(content);
    if !s.starts_with("---") {
        return s;
    }
    match frontmatter_bounds(s) {
        Ok((after_opener, closing)) => &after_opener[..closing],
        Err(_) => s,
    }
}

fn find_closing_delim(s: &str) -> Option<usize> {
    let mut pos = 0;
    while pos < s.len() {
        let rest = &s[pos..];
        let line_end = rest.find('\n');
        let line = match line_end {
            Some(idx) => &rest[..idx],
            None => rest,
        };
        let trimmed = line.trim_end_matches([' ', '\t', '\r']);
        if trimmed == "---" {
            return Some(pos);
        }
        match line_end {
            Some(idx) => pos += idx + 1,
            None => break,
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

/// Work intent labels — the v2 branch-prefix set (charter §6.4).
const WORK_TYPE_VALUES: &[&str] = &[
    "feat",
    "fix",
    "docs",
    "refactor",
    "test",
    "chore",
    "ci",
    "hotfix",
    "plan",
    "spike",
    "experiment",
];

const ESTIMATE_VALUES: &[&str] = &["XS", "S", "M", "L", "XL"];

pub(crate) fn get_string_field(data: &HashMap<String, serde_yaml::Value>, key: &str) -> String {
    match data.get(key) {
        Some(serde_yaml::Value::String(s)) => {
            if s == "null" || s == "~" {
                String::new()
            } else {
                s.clone()
            }
        }
        Some(serde_yaml::Value::Bool(b)) => b.to_string(),
        Some(serde_yaml::Value::Number(n)) => n.to_string(),
        Some(serde_yaml::Value::Null) | None => String::new(),
        Some(v) => format!("{v:?}"),
    }
}

pub(crate) fn is_field_empty(data: &HashMap<String, serde_yaml::Value>, key: &str) -> bool {
    match data.get(key) {
        None | Some(serde_yaml::Value::Null) => true,
        Some(serde_yaml::Value::String(s)) => s.is_empty() || s == "null" || s == "~",
        Some(serde_yaml::Value::Sequence(seq)) => seq.is_empty(),
        _ => false,
    }
}

fn validate_required_fields(
    data: &HashMap<String, serde_yaml::Value>,
    required: &[&str],
) -> Vec<ValidationError> {
    required
        .iter()
        .filter(|&&field| is_field_empty(data, field))
        .map(|&field| ValidationError {
            field: field.into(),
            message: "required field is missing or empty".into(),
        })
        .collect()
}

fn validate_enum(
    data: &HashMap<String, serde_yaml::Value>,
    field: &str,
    allowed: &[&str],
) -> Vec<ValidationError> {
    let val = get_string_field(data, field);
    if val.is_empty() {
        return Vec::new();
    }
    if allowed.contains(&val.as_str()) {
        return Vec::new();
    }
    vec![ValidationError {
        field: field.into(),
        message: format!(
            "invalid value \"{val}\", must be one of: {}",
            allowed.join(", ")
        ),
    }]
}

fn validate_optional_enum(
    data: &HashMap<String, serde_yaml::Value>,
    field: &str,
    allowed: &[&str],
) -> Vec<ValidationError> {
    if is_field_empty(data, field) {
        return Vec::new();
    }
    validate_enum(data, field, allowed)
}

fn validate_array_fields(
    data: &HashMap<String, serde_yaml::Value>,
    fields: &[&str],
) -> Vec<ValidationError> {
    let mut errs = Vec::new();
    for &field in fields {
        match data.get(field) {
            None | Some(serde_yaml::Value::Null | serde_yaml::Value::Sequence(_)) => {}
            Some(v) => {
                errs.push(ValidationError {
                    field: field.into(),
                    message: format!("must be an array, got {v:?}"),
                });
            }
        }
    }
    errs
}

fn check_template_sentinels(
    data: &HashMap<String, serde_yaml::Value>,
    fields: &[&str],
) -> Vec<ValidationWarning> {
    let mut warnings = Vec::new();
    for &field in fields {
        let val = get_string_field(data, field);
        if val.is_empty() {
            continue;
        }
        if val.contains('{') || val.contains('}') {
            warnings.push(ValidationWarning::presentation(
                field,
                "contains unfilled template sentinel",
            ));
        }
        if val.to_uppercase().contains("PLACEHOLDER") {
            warnings.push(ValidationWarning::presentation(
                field,
                "contains placeholder value",
            ));
        }
    }
    warnings
}

fn validate_sections(body: &[u8], required: &[String]) -> Vec<ValidationWarning> {
    let body_str = String::from_utf8_lossy(body);
    let mut warnings = Vec::new();
    for section in required {
        let has_section =
            body_str.contains(&format!("\n{section}")) || body_str.starts_with(section.as_str());
        if !has_section {
            warnings.push(ValidationWarning::presentation(
                "body",
                format!("missing required section \"{section}\""),
            ));
        }
    }
    warnings
}

fn missing_title(data: &HashMap<String, serde_yaml::Value>) -> Option<ValidationWarning> {
    is_field_empty(data, "title")
        .then(|| ValidationWarning::presentation("title", "required field is missing or empty"))
}

fn standalone_reason_problem(has_epic: bool, reason: &str) -> Option<ValidationWarning> {
    let message = match (has_epic, reason.trim().is_empty()) {
        (false, true) => "required when epic_id is null",
        (true, false) => "must be null when epic_id is present",
        _ => return None,
    };
    Some(ValidationWarning::presentation(
        "standalone_reason",
        message,
    ))
}

pub(crate) fn canonical_identity(
    path: &Path,
    data: &HashMap<String, serde_yaml::Value>,
    valid: impl Fn(&str) -> bool,
    expected: &str,
) -> (String, Vec<ValidationError>, Vec<ValidationWarning>) {
    let id = get_string_field(data, "id");
    let alias = get_string_field(data, "format_id");
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    let canonical = if valid(&id) {
        if !alias.is_empty() && alias != id {
            errors.push(ValidationError {
                field: "format_id".into(),
                message: format!("conflicts with canonical id {id}"),
            });
        }
        id
    } else if valid(&alias) {
        warnings.push(ValidationWarning {
            field: "format_id".into(),
            message: "historical dual-identity record; new records use one stable id".into(),
            clearing: &crate::remedy::DUAL_IDENTITY,
        });
        alias
    } else {
        if !id.is_empty() {
            errors.push(ValidationError {
                field: "id".into(),
                message: format!("does not match {expected}"),
            });
        }
        String::new()
    };
    // The hidden record identity (SPC-013 R-1): optional until a line's
    // backfill, and a lower-case UUIDv4 whenever present.
    let uid = get_string_field(data, "uid");
    if !uid.is_empty() && !crate::ids::is_uid(&uid) {
        errors.push(ValidationError {
            field: "uid".into(),
            message: "must be the lower-case UUIDv4 `new` wrote; a uid is never edited".into(),
        });
    }
    // OS text rule (issue 79): compared with an ASCII id, so the display form
    // (an escape for an invalid byte) never equals it either.
    let base = path
        .file_stem()
        .map(|s| crate::git::GitName::from_os_str(s).display().to_string())
        .unwrap_or_default();
    if !canonical.is_empty() && base != canonical {
        errors.push(ValidationError {
            field: "id".into(),
            message: format!(
                "filename \"{}\" does not match stable id \"{canonical}\"",
                path.file_name()
                    .map(|s| crate::git::GitName::from_os_str(s).display().to_string())
                    .unwrap_or_default()
            ),
        });
    }
    (canonical, errors, warnings)
}

// ---------------------------------------------------------------------------
// Task validation
// ---------------------------------------------------------------------------

const TASK_REQUIRED_FIELDS: &[&str] = &["id", "status", "work_type"];

const TASK_STATUS_VALUES: &[&str] = &["todo", "blocked", "in_progress", "complete", "cancelled"];

const TASK_ARRAY_FIELDS: &[&str] = &["acceptance", "tests", "specs", "depends_on"];

const TASK_TEMPLATE_SENTINEL_FIELDS: &[&str] = &["id", "title", "epic_id"];

/// Validate a task markdown file at the given path.
///
/// Returns blocking validation errors and non-blocking warnings.
///
/// # Errors
///
/// Returns `ValidateError` on I/O or frontmatter parsing failures.
pub fn validate_task(
    path: &Path,
    opts: &ValidateOptions,
) -> Result<(Vec<ValidationError>, Vec<ValidationWarning>), ValidateError> {
    let content = std::fs::read(path)?;
    Ok(validate_task_frontmatter(
        path,
        opts,
        parse_frontmatter(&content)?,
        None,
        Presentation::Required,
    ))
}

/// [`validate_task`] sharing a [`ValidationCache`] across multiple records in
/// one validation run (TSK-1760).
///
/// # Errors
///
/// Returns `ValidateError` on I/O or frontmatter parsing failures.
pub fn validate_task_with_cache(
    path: &Path,
    opts: &ValidateOptions,
    cache: &mut ValidationCache,
) -> Result<(Vec<ValidationError>, Vec<ValidationWarning>), ValidateError> {
    let content = std::fs::read(path)?;
    Ok(validate_task_frontmatter(
        path,
        opts,
        parse_frontmatter(&content)?,
        Some(cache),
        Presentation::Required,
    ))
}

/// [`validate_task`] on a record already read and parsed, for a caller that
/// has the parsed front matter for another check (TSK-1516).
#[allow(clippy::needless_pass_by_value)]
fn validate_task_frontmatter(
    path: &Path,
    opts: &ValidateOptions,
    (data, body): Frontmatter,
    mut cache: Option<&mut ValidationCache>,
    presentation: Presentation,
) -> (Vec<ValidationError>, Vec<ValidationWarning>) {
    let mut errs = Vec::new();
    let mut warns = Vec::new();

    // Required fields.
    errs.extend(validate_required_fields(&data, TASK_REQUIRED_FIELDS));
    presentation.report(missing_title(&data), &mut errs, &mut warns);

    // Template sentinels.
    presentation.report(
        check_template_sentinels(&data, TASK_TEMPLATE_SENTINEL_FIELDS),
        &mut errs,
        &mut warns,
    );

    let (id, identity_errors, identity_warnings) =
        canonical_identity(path, &data, is_valid_task_format_id, "TSK-NNN");
    errs.extend(identity_errors);
    warns.extend(identity_warnings);
    let integration_target = get_string_field(&data, "integration_target");
    if is_canonical_task_format_id(&id) && integration_target.trim().is_empty() {
        errs.push(ValidationError {
            field: "integration_target".into(),
            message: "required for canonical TSK-NNN records".into(),
        });
    } else if !integration_target.trim().is_empty() && !is_stable_work_target(&integration_target) {
        errs.push(ValidationError {
            field: "integration_target".into(),
            message:
                "must name a stable non-task branch, not a tag, object ID, or revision expression"
                    .into(),
        });
    }

    let epic_id = get_string_field(&data, "epic_id");
    let standalone_reason = get_string_field(&data, "standalone_reason");
    presentation.report(
        standalone_reason_problem(!epic_id.is_empty(), &standalone_reason),
        &mut errs,
        &mut warns,
    );
    if !epic_id.is_empty() && !is_valid_epic_format_id(&epic_id) {
        errs.push(ValidationError {
            field: "epic_id".into(),
            message: "does not match EPC-NNN".into(),
        });
    }
    errs.extend(task_parent_line_error(&data));
    warns.extend(task_order_warnings(&data));

    // Enum validations.
    errs.extend(validate_enum(&data, "status", TASK_STATUS_VALUES));
    errs.extend(validate_enum(&data, "work_type", WORK_TYPE_VALUES));
    errs.extend(validate_optional_enum(&data, "estimate", ESTIMATE_VALUES));
    errs.extend(validate_optional_enum(
        &data,
        "role",
        &[crate::workgraph::release_line::RELEASE_ROLE],
    ));

    // Array fields.
    errs.extend(validate_array_fields(&data, TASK_ARRAY_FIELDS));

    // Section checks.
    presentation.report(
        validate_sections(&body, &opts.task_required_sections),
        &mut errs,
        &mut warns,
    );

    let body_text = String::from_utf8_lossy(&body);
    errs.extend(unchecked_legacy_criteria(&data, &body_text));

    warns.extend(task_body_warnings(&data, &body_text));
    let repo_root = record_repo_root(path);
    let (outcome_errors, outcome_warnings) = outcome_findings(
        &data,
        &body_text,
        repo_root.as_deref(),
        false,
        cache.as_deref_mut(),
        presentation,
    );
    errs.extend(outcome_errors);
    warns.extend(outcome_warnings);

    let (selection_errors, selection_warnings) =
        awaiting_selection_findings(&data, &body_text, repo_root.as_deref(), presentation);
    errs.extend(selection_errors);
    warns.extend(selection_warnings);
    if epic_id.is_empty() && get_string_field(&data, "status") == "complete" {
        if let Some(root) = repo_root.as_deref() {
            let pulls = landed_pull_requests(root, &id, cache);
            if pulls > 1 {
                warns.push(ValidationWarning {
                    field: "standalone_reason".into(),
                    message: format!(
                        "standalone task {id} was completed by {pulls} pull requests; a standalone task is one reviewable pull request (SPC-013 R-66)"
                    ),
                    clearing: &crate::remedy::STANDALONE_SPLIT,
                });
            }
        }
    }

    (errs, warns)
}

/// Legacy checkboxes carry the results when a task has no active acceptance block.
fn unchecked_legacy_criteria(
    data: &HashMap<String, serde_yaml::Value>,
    body: &str,
) -> Option<ValidationError> {
    (get_string_field(data, "status") == "complete"
        && body.contains("- [ ]")
        && !crate::workgraph::record_text::acceptance_blocks(body)
            .iter()
            .any(|block| !block.is_superseded()))
    .then(|| ValidationError {
        field: "body".into(),
        message: "complete task still has unchecked acceptance criteria".into(),
    })
}

/// The warnings an open task's body earns: no deliverables named, or an
/// estimate that plans by a day of its own (TSK-1837).
fn task_body_warnings(
    data: &HashMap<String, serde_yaml::Value>,
    body: &str,
) -> impl Iterator<Item = ValidationWarning> {
    deliverables_warning(data, body)
        .into_iter()
        .chain(own_date::own_date_warning(data, body))
}

/// An open task names what it delivers and where it goes; a closed record
/// is history and never warns (sathyassn/codeflow#40).
fn deliverables_warning(
    data: &HashMap<String, serde_yaml::Value>,
    body: &str,
) -> Option<ValidationWarning> {
    let open = matches!(
        get_string_field(data, "status").as_str(),
        "todo" | "blocked" | "in_progress"
    );
    (open && !crate::workgraph::record_text::names_deliverables(body)).then(|| ValidationWarning {
        field: "deliverables".into(),
        message: "open task names no deliverables: no filled `## Deliverables` section and no path in its Description".into(),
        clearing: &crate::remedy::TASK_DELIVERABLES,
    })
}

/// The Outcome rule (TSK-435) for one task or epic, and an epic's
/// Deliverables: a record whose status is terminal is never flagged; an
/// open record that states its Outcome is clean. An unreadable adoption
/// marker blocks a record with a missing Outcome. With a readable marker,
/// the docs check warns about the missing prose. The strict check blocks
/// records created after adoption. An epic created after adoption also
/// warns when it names no Deliverables.
fn outcome_findings(
    data: &HashMap<String, serde_yaml::Value>,
    body: &str,
    repo_root: Option<&Path>,
    epic: bool,
    cache: Option<&mut ValidationCache>,
    presentation: Presentation,
) -> (Vec<ValidationError>, Vec<ValidationWarning>) {
    use crate::workgraph::outcome::{Adoption, MARKER_KEY};
    use crate::workgraph::record_text::{epic_names_deliverables, outcome_line, OutcomeLine};
    const RAW: &str =
        "a template token in an Outcome must be in a code span, such as `` `<who>` ``";

    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    if matches!(
        get_string_field(data, "status").as_str(),
        "complete" | "cancelled" | "archived"
    ) {
        return (errors, warnings);
    }
    let owned_adoption;
    let adoption = match (repo_root, cache) {
        (Some(root), Some(cache)) => cache.adoption(root),
        (Some(root), None) => {
            owned_adoption = Adoption::of(root);
            &owned_adoption
        }
        (None, _) => {
            owned_adoption = Adoption::Unmarked;
            &owned_adoption
        }
    };
    let uid = get_string_field(data, "uid");
    let later =
        matches!(adoption, Adoption::Marked(present) if !uid.is_empty() && !present.contains(&uid));
    let line = outcome_line(body);
    if line != OutcomeLine::Stated {
        let raw = line == OutcomeLine::RawToken;
        let warn = || ValidationWarning {
            field: "outcome".into(),
            message: if raw {
                format!("open record has no filled `## Outcome` section: {RAW}")
            } else {
                "open record has no filled `## Outcome` section".into()
            },
            clearing: &crate::remedy::RECORD_OUTCOME,
        };
        match adoption {
            Adoption::Unreadable(why) => errors.push(ValidationError {
                field: "outcome".into(),
                message: format!(
                    "cannot tell whether this record must state its `## Outcome`: {why}; fix `{MARKER_KEY}` in .codeflow/project.toml or add the section"
                ),
            }),
            _ if later && raw && matches!(presentation, Presentation::Required) => errors.push(ValidationError {
                field: "outcome".into(),
                message: format!(
                    "record created after this project adopted the `## Outcome` section has a template token in its line: {RAW}, and fill the line as: after this merges, <who> can <do what>"
                ),
            }),
            _ if later && matches!(presentation, Presentation::Required) => errors.push(ValidationError {
                field: "outcome".into(),
                message: "record created after this project adopted the `## Outcome` section has none filled; add one line under `## Outcome`: after this merges, <who> can <do what>".into(),
            }),
            _ => warnings.push(warn()),
        }
    }
    if epic && later && !epic_names_deliverables(body) {
        warnings.push(ValidationWarning {
            field: "deliverables".into(),
            message: "open epic names no deliverables: no filled `## Deliverables` section".into(),
            clearing: &crate::remedy::EPIC_DELIVERABLES,
        });
    }
    (errors, warnings)
}

/// The repository root of a record under `project-management/`.
fn record_repo_root(record: &Path) -> Option<std::path::PathBuf> {
    record
        .ancestors()
        .find(|dir| {
            dir.file_name()
                .is_some_and(|name| name == "project-management")
        })
        .and_then(Path::parent)
        .map(Path::to_path_buf)
}

/// A join awaiting selection (SPC-013 R-43) is a valid record that no
/// context starts: it is `blocked` with the reason "awaiting selection" and
/// the referenced plan or decision path as its revisit event, and that path
/// exists.
fn awaiting_selection_findings(
    data: &std::collections::HashMap<String, serde_yaml::Value>,
    body: &str,
    repo_root: Option<&Path>,
    presentation: Presentation,
) -> (Vec<ValidationError>, Vec<ValidationWarning>) {
    let path = get_string_field(data, "awaiting_selection");
    if path.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let mut errs = Vec::new();
    let mut fail = |message: String| {
        errs.push(ValidationError {
            field: "awaiting_selection".into(),
            message,
        });
    };
    if get_string_field(data, "status") != "blocked" {
        fail("a join awaiting selection is `blocked`".into());
    }
    if let Some(root) = repo_root {
        let relative = Path::new(&path);
        if relative.is_absolute()
            || relative
                .components()
                .any(|part| matches!(part, std::path::Component::ParentDir))
            || !root.join(relative).exists()
        {
            fail(format!(
                "`{path}` must be a path that exists in the repository"
            ));
        }
    }
    let mut warnings = Vec::new();
    let blocker = crate::workgraph::record_text::parse_blocker(body).unwrap_or_default();
    let mut prose = Vec::new();
    if blocker.reason != "awaiting selection" {
        prose.push(ValidationWarning::presentation(
            "awaiting_selection",
            "its `## Blocker` reason is `awaiting selection`",
        ));
    }
    if blocker.revisit.trim_matches('`') != path {
        prose.push(ValidationWarning::presentation(
            "awaiting_selection",
            format!("its `## Blocker` revisit event is `{path}`"),
        ));
    }
    presentation.report(prose, &mut errs, &mut warnings);
    (errs, warnings)
}

/// How many merges in the history of `HEAD` landed a branch carrying
/// `task_id`: merges whose merged-in branch names the task (`Merge pull
/// request #N from <prefix>/TSK-NNN-...`, `Merge branch '<prefix>/TSK-NNN-...'`).
/// A catch-up merge of the target into the task branch (`Merge
/// remote-tracking branch 'origin/main' into task/TSK-NNN-...`) names the
/// task only as its destination, so it is not a landing. The whole history
/// is read, not only the first-parent line, so a task that landed twice on
/// an integration line still counts twice after that line lands on `main`.
/// `codeflow integrate` fast-forwards and writes no merge, so its landings
/// are not counted. Zero when git is unavailable.
fn landed_pull_requests(
    repo_root: &Path,
    task_id: &str,
    cache: Option<&mut ValidationCache>,
) -> usize {
    let needle = format!("/{task_id}-");
    let read_sources = || -> Vec<String> {
        let Ok(out) = crate::git::command()
            .arg("-C")
            .arg(repo_root)
            .args(["log", "--merges", "--format=%s", "HEAD"])
            .output()
        else {
            return Vec::new();
        };
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(merged_in)
            .map(str::to_owned)
            .collect()
    };
    if let Some(cache) = cache {
        let sources = cache
            .merge_sources
            .entry(repo_root.to_path_buf())
            .or_insert_with(read_sources);
        sources
            .iter()
            .filter(|source| source.contains(&needle))
            .count()
    } else {
        read_sources()
            .iter()
            .filter(|source| source.contains(&needle))
            .count()
    }
}

/// The merged-in side of a merge subject: the text after `Merge ` and before
/// ` into `, which git and GitHub both write first. `None` for a subject that
/// is not a merge subject.
fn merged_in(subject: &str) -> Option<&str> {
    let rest = subject.strip_prefix("Merge ")?;
    Some(rest.split_once(" into ").map_or(rest, |(source, _)| source))
}

// ---------------------------------------------------------------------------
// Epic validation
// ---------------------------------------------------------------------------

const EPIC_REQUIRED_FIELDS: &[&str] = &["id", "status", "work_type"];

const EPIC_STATUS_VALUES: &[&str] = &[
    "draft",
    "planning",
    "in_progress",
    "blocked",
    "complete",
    "cancelled",
    "archived",
];

const EPIC_TEMPLATE_SENTINEL_FIELDS: &[&str] = &["id", "title"];

/// A task record never carries `parent_line`: only an epic declares the
/// line it lands on (TSK-1286).
fn task_parent_line_error(data: &HashMap<String, serde_yaml::Value>) -> Option<ValidationError> {
    let field = crate::workgraph::line_adoption::PARENT_LINE_FIELD;
    data.get(field)
        .is_some_and(|value| !value.is_null())
        .then(|| ValidationError {
            field: field.into(),
            message: "only an epic record declares the line it lands on; remove it from the task and declare it on the task's epic".into(),
        })
}

/// The order fields of a task (TSK-1838): `place` belongs on the epic, and a
/// `first` mark on an open task holds exactly `by`, `reason` and `at`. A mark
/// on a complete or cancelled task has ended and is not judged. Both keys
/// are new, and a project may use either for something of its own, so another
/// value warns and is left out of the order.
fn task_order_warnings(data: &HashMap<String, serde_yaml::Value>) -> Vec<ValidationWarning> {
    use crate::workgraph::first_mark::{is_closed, parse_first, FIRST_FIELD, PLACE_FIELD};
    let mut found = Vec::new();
    if data.get(PLACE_FIELD).is_some_and(|value| !value.is_null()) {
        found.push(ValidationWarning::order(
            PLACE_FIELD,
            "a place belongs to the feature and is not read here; remove it from the task and set it on the task's epic",
        ));
    }
    if !is_closed(&get_string_field(data, "status")) {
        if let Err(message) = parse_first(data.get(FIRST_FIELD)) {
            found.push(ValidationWarning::order(FIRST_FIELD, message));
        }
    }
    found
}

/// Validate an epic markdown file at the given path.
///
/// Returns blocking validation errors and non-blocking warnings.
///
/// # Errors
///
/// Returns `ValidateError` on I/O or frontmatter parsing failures.
pub fn validate_epic(
    path: &Path,
    opts: &ValidateOptions,
) -> Result<(Vec<ValidationError>, Vec<ValidationWarning>), ValidateError> {
    let content = std::fs::read(path)?;
    Ok(validate_epic_frontmatter(
        path,
        opts,
        parse_frontmatter(&content)?,
        None,
        Presentation::Required,
    ))
}

/// [`validate_epic`] sharing a [`ValidationCache`] across multiple records in
/// one validation run (TSK-1760).
///
/// # Errors
///
/// Returns `ValidateError` on I/O or frontmatter parsing failures.
pub fn validate_epic_with_cache(
    path: &Path,
    opts: &ValidateOptions,
    cache: &mut ValidationCache,
) -> Result<(Vec<ValidationError>, Vec<ValidationWarning>), ValidateError> {
    let content = std::fs::read(path)?;
    Ok(validate_epic_frontmatter(
        path,
        opts,
        parse_frontmatter(&content)?,
        Some(cache),
        Presentation::Required,
    ))
}

/// [`validate_epic`] on a record already read and parsed, for a caller that
/// has the parsed front matter for another check (TSK-1516).
#[allow(clippy::needless_pass_by_value)]
fn validate_epic_frontmatter(
    path: &Path,
    opts: &ValidateOptions,
    (data, body): Frontmatter,
    cache: Option<&mut ValidationCache>,
    presentation: Presentation,
) -> (Vec<ValidationError>, Vec<ValidationWarning>) {
    let mut errs = Vec::new();
    let mut warns = Vec::new();

    // Required fields.
    errs.extend(validate_required_fields(&data, EPIC_REQUIRED_FIELDS));
    presentation.report(missing_title(&data), &mut errs, &mut warns);

    // Template sentinels.
    presentation.report(
        check_template_sentinels(&data, EPIC_TEMPLATE_SENTINEL_FIELDS),
        &mut errs,
        &mut warns,
    );

    let (id, identity_errors, identity_warnings) =
        canonical_identity(path, &data, is_valid_epic_format_id, "EPC-NNN");
    errs.extend(identity_errors);
    warns.extend(identity_warnings);

    // Enum validations.
    errs.extend(validate_enum(&data, "status", EPIC_STATUS_VALUES));
    errs.extend(validate_enum(&data, "work_type", WORK_TYPE_VALUES));

    // Section checks.
    presentation.report(
        validate_sections(&body, &opts.epic_required_sections),
        &mut errs,
        &mut warns,
    );

    errs.extend(validate_array_fields(
        &data,
        &["capabilities", "adrs", "specs"],
    ));

    if let Err(message) = crate::workgraph::line_adoption::parse(data.get("line_adoptions")) {
        errs.push(ValidationError {
            field: "line_adoptions".into(),
            message,
        });
    }
    let parent_line = crate::workgraph::line_adoption::PARENT_LINE_FIELD;
    if let Err(message) =
        crate::workgraph::line_adoption::check_parent_line(&id, data.get(parent_line))
    {
        errs.push(ValidationError {
            field: parent_line.into(),
            message,
        });
    }
    let place = crate::workgraph::first_mark::PLACE_FIELD;
    if let Err(message) = crate::workgraph::first_mark::parse_place(data.get(place)) {
        warns.push(ValidationWarning::order(place, message));
    }

    let body_text = String::from_utf8_lossy(&body);
    let (outcome_errors, outcome_warnings) = outcome_findings(
        &data,
        &body_text,
        record_repo_root(path).as_deref(),
        true,
        cache,
        presentation,
    );
    errs.extend(outcome_errors);
    warns.extend(outcome_warnings);
    warns.extend(own_date::own_date_warning(&data, &body_text));

    (errs, warns)
}

// ---------------------------------------------------------------------------
// Spec validation
// ---------------------------------------------------------------------------

const SPEC_REQUIRED_FIELDS: &[&str] = &["id", "status"];
/// `implemented` stays readable on older specs; it is derived and never
/// written on new ones (SPC-013 R-32, R-51).
const SPEC_STATUS_VALUES: &[&str] = &["draft", "approved", "superseded", "implemented"];

/// Validate a specification record.
///
/// # Errors
///
/// Returns `ValidateError` on I/O or frontmatter parsing failures.
pub fn validate_spec(
    path: &Path,
    opts: &ValidateOptions,
) -> Result<(Vec<ValidationError>, Vec<ValidationWarning>), ValidateError> {
    let content = std::fs::read(path)?;
    Ok(validate_spec_frontmatter(
        path,
        opts,
        parse_frontmatter(&content)?,
        None,
        Presentation::Required,
    ))
}

/// [`validate_spec`] on a record already read and parsed, for a caller that
/// has the parsed front matter for another check (TSK-1516).
#[allow(clippy::needless_pass_by_value)]
fn validate_spec_frontmatter(
    path: &Path,
    opts: &ValidateOptions,
    (data, body): Frontmatter,
    _cache: Option<&mut ValidationCache>,
    presentation: Presentation,
) -> (Vec<ValidationError>, Vec<ValidationWarning>) {
    let mut errors = validate_required_fields(&data, SPEC_REQUIRED_FIELDS);
    let mut warnings = Vec::new();
    presentation.report(missing_title(&data), &mut errors, &mut warnings);
    presentation.report(
        check_template_sentinels(&data, &["id", "title"]),
        &mut errors,
        &mut warnings,
    );
    let (_id, identity_errors, identity_warnings) =
        canonical_identity(path, &data, is_valid_spec_format_id, "SPC-NNN");
    errors.extend(identity_errors);
    warnings.extend(identity_warnings);
    errors.extend(validate_enum(&data, "status", SPEC_STATUS_VALUES));
    presentation.report(
        validate_sections(&body, &opts.spec_required_sections),
        &mut errors,
        &mut warnings,
    );
    errors.extend(validate_array_fields(&data, &["supersedes"]));

    match open_questions(&data) {
        Err(message) => errors.push(ValidationError {
            field: "open_questions".into(),
            message,
        }),
        Ok(Some(open))
            if !open.is_empty()
                && matches!(
                    get_string_field(&data, "status").as_str(),
                    "approved" | "implemented"
                ) =>
        {
            errors.push(ValidationError {
                field: "open_questions".into(),
                message: format!(
                    "an approved or implemented spec lists no open question; still open: {}",
                    open.join("; ")
                ),
            });
        }
        Ok(_) => {}
    }
    (errors, warnings)
}

/// The questions a spec still leaves open, read from its `open_questions`
/// frontmatter list (TSK-135). `None` when the field is absent: a spec
/// written before the field existed stays readable, but approving one needs
/// the list (see the lifecycle judge). The `## Open questions` section is
/// prose and is never parsed. Null, a scalar, a map or a list item that is
/// not a non-empty string is an error.
pub(crate) fn open_questions(
    data: &HashMap<String, serde_yaml::Value>,
) -> Result<Option<Vec<String>>, String> {
    let invalid =
        || "open_questions must be a list of the questions still open, `[]` when none".to_string();
    match data.get("open_questions") {
        None => Ok(None),
        Some(serde_yaml::Value::Sequence(items)) => items
            .iter()
            .map(|item| match item {
                serde_yaml::Value::String(text) if !text.trim().is_empty() => {
                    Ok(text.trim().to_string())
                }
                _ => Err(invalid()),
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Some),
        Some(_) => Err(invalid()),
    }
}

#[cfg(test)]
mod outcome_tests;

#[cfg(test)]
mod tests {
    #[test]
    fn r21_frontmatter_refuses_undecodable_target_identity() {
        assert!(
            super::parse_frontmatter(b"---\nid: TSK-001\nintegration_target: caf\xff\n---\n")
                .is_err()
        );
    }

    use std::str::FromStr;

    use crate::models::{EpicStatus, TaskStatus};

    use super::*;

    #[test]
    fn merged_in_reads_the_source_side_of_merge_subjects() {
        for (subject, source) in [
            (
                "Merge pull request #10 from task/TSK-197-native-windows",
                Some("pull request #10 from task/TSK-197-native-windows"),
            ),
            (
                "Merge branch 'task/TSK-001-a' into feat/line",
                Some("branch 'task/TSK-001-a'"),
            ),
            (
                "Merge branch 'task/TSK-001-a'",
                Some("branch 'task/TSK-001-a'"),
            ),
            (
                "Merge remote-tracking branch 'origin/main' into task/TSK-197-native-windows",
                Some("remote-tracking branch 'origin/main'"),
            ),
            ("Merge main into fix/TSK-201-ci-env-hermetic", Some("main")),
            ("fix: merge task/TSK-001-a", None),
        ] {
            assert_eq!(merged_in(subject), source, "{subject}");
        }
    }

    fn valid_task_content() -> String {
        r#"---
id: "TSK-022"
epic_id: "EPC-022"
standalone_reason: null
integration_target: main
title: "Test task"
status: "in_progress"
work_type: "feat"
priority: "high"
estimate: "M"
acceptance:
  - "All tests pass"
tests:
  - "crates/codeflow-core/src/"
specs: []
depends_on: []
---
## Description
Some description

## Outcome
after this merges, a tester can check the task

## Deliverables
- the change: `crates/codeflow-core/src/`

## Acceptance Criteria
Some criteria
"#
        .to_string()
    }

    fn valid_epic_content() -> String {
        r#"---
id: "EPC-022"
title: "Test epic"
status: "in_progress"
work_type: "feat"
priority: "high"
---
## Summary
Summary

## Outcome
after this merges, a tester can check the epic

## Acceptance Criteria
Criteria
"#
        .to_string()
    }

    // -- parse_frontmatter --

    #[test]
    fn test_parse_frontmatter_valid() {
        let content = b"---\ntitle: hello\nstatus: draft\n---\nBody here";
        let (data, body) = parse_frontmatter(content).unwrap();
        assert_eq!(get_string_field(&data, "title"), "hello");
        assert!(String::from_utf8_lossy(&body).contains("Body here"));
    }

    #[test]
    fn test_parse_frontmatter_missing_opener() {
        let content = b"No frontmatter here";
        assert!(parse_frontmatter(content).is_err());
    }

    #[test]
    fn test_parse_frontmatter_missing_closer() {
        let content = b"---\ntitle: hello\nNo closing delimiter";
        assert!(parse_frontmatter(content).is_err());
    }

    #[test]
    fn test_parse_frontmatter_empty_yaml() {
        let content = b"---\n---\nBody";
        assert!(parse_frontmatter(content).is_err());
    }

    #[test]
    fn test_parse_frontmatter_with_bom() {
        let mut content = Vec::from(b"\xEF\xBB\xBF" as &[u8]);
        content.extend_from_slice(b"---\ntitle: hello\n---\nBody");
        let (data, _) = parse_frontmatter(&content).unwrap();
        assert_eq!(get_string_field(&data, "title"), "hello");
    }

    // -- task validation --

    #[test]
    fn test_validate_task_valid() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("TSK-022.md");
        std::fs::write(&path, valid_task_content()).unwrap();

        let opts = ValidateOptions::default();
        let (errs, warns) = validate_task(&path, &opts).unwrap();
        assert!(errs.is_empty(), "Expected no errors, got: {errs:?}");
        assert!(warns.is_empty(), "Expected no warnings, got: {warns:?}");
    }

    /// The deliverables warnings of a task with `status` whose body, from
    /// `## Description` on, is `body` (sathyassn/codeflow#40).
    fn deliverables_warnings(status: &str, body: &str) -> Vec<String> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("TSK-022.md");
        let content = valid_task_content()
            .replace("status: \"in_progress\"", &format!("status: \"{status}\""));
        let (front, _) = content.split_once("## Description").unwrap();
        std::fs::write(&path, format!("{front}{body}")).unwrap();
        let (_, warns) = validate_task(&path, &ValidateOptions::default()).unwrap();
        warns
            .iter()
            .filter(|warning| warning.message.contains("names no deliverables"))
            .map(ToString::to_string)
            .collect()
    }

    fn task_body(description: &str, deliverables: Option<&str>) -> String {
        let section = deliverables
            .map(|text| format!("## Deliverables\n\n{text}\n\n"))
            .unwrap_or_default();
        format!(
            "## Description\n\n{description}\n\n{section}## Acceptance Criteria\n\n- AC-1 it works\n"
        )
    }

    /// sathyassn/codeflow#40: an open task with no filled `## Deliverables`
    /// section and no path in its Description warns; a template comment
    /// alone fills nothing.
    #[test]
    fn an_open_task_that_names_no_deliverables_warns() {
        let comment = "<!-- `- <output>: <path>`, such as `docs/guide.md` -->";
        for status in ["todo", "blocked", "in_progress"] {
            for body in [
                task_body("Some description", None),
                task_body("Some description", Some(comment)),
                task_body(&format!("{comment}\nSome description"), Some("-")),
            ] {
                let warned = deliverables_warnings(status, &body);
                assert_eq!(warned.len(), 1, "{status}: {body}\n{warned:?}");
                assert!(warned[0].contains("`## Deliverables`"), "{warned:?}");
            }
        }
    }

    /// sathyassn/codeflow#40: a filled `## Deliverables` section, even a
    /// provisional home, silences the warning.
    #[test]
    fn a_task_with_a_filled_deliverables_section_does_not_warn() {
        for deliverables in [
            "- the guide: `docs/guide.md`",
            "- a decision record: provisional, decided by the structure review",
            "```text\ndocs/\n  guide.md\n```",
        ] {
            let body = task_body("Some description", Some(deliverables));
            assert!(
                deliverables_warnings("todo", &body).is_empty(),
                "{deliverables}"
            );
        }
    }

    /// sathyassn/codeflow#40: a path in the Description silences the
    /// warning; a URL, a command or a word with a slash is no path.
    #[test]
    fn a_path_in_the_description_names_a_deliverable() {
        for description in [
            "Edits `crates/codeflow-core/src/lib.rs`.",
            "Rewrites docs/cli.md for the new flag.",
            "Adds a page under docs/guides/.",
            "Updates `AGENTS.md` and nothing else.",
            "Moves the policy (`.codeflow/policy.json`) default.",
        ] {
            let body = task_body(description, None);
            assert!(
                deliverables_warnings("todo", &body).is_empty(),
                "{description}"
            );
        }
        for description in [
            "Choose one and/or the other.",
            "See https://example.com/a/b.md for context.",
            "Runs `codeflow validate --docs` on the result.",
        ] {
            let body = task_body(description, None);
            assert_eq!(
                deliverables_warnings("todo", &body).len(),
                1,
                "{description}"
            );
        }
    }

    /// Every case whose deliverables warning disagrees with `warns`, one
    /// line each, so a run shows the result of every case at once.
    fn wrong_cases(cases: &[&str], warns: bool, body: impl Fn(&str) -> String) -> Vec<String> {
        cases
            .iter()
            .filter(|case| deliverables_warnings("todo", &body(case)).is_empty() == warns)
            .map(|case| format!("{case:?} (expected warning: {warns})"))
            .collect()
    }

    /// Review round 1 (PR 44): paths are read from the parsed Markdown, so
    /// a link destination, emphasis, a double-backtick span, a bare file
    /// name and a long extension all name a path, and a version, and/or or
    /// a URL never does, in a code span or out of one.
    #[test]
    fn paths_are_read_from_the_markdown_and_non_paths_are_rejected() {
        let description = |text: &str| task_body(text, None);
        let mut wrong = wrong_cases(
            &[
                "Rewrites AGENTS.md.",
                "Updates docs/a.markdown.",
                "Edits [the guide](docs/guide.md).",
                "Edits **docs/guide.md**.",
                "Edits ``AGENTS.md``.",
                "Edits docs/\u{65e5}\u{672c}\u{8a9e}.md.",
                "Adds `.gitignore` entries.",
                "Fixes `crates/codeflow-core/src/lib.rs:42`.",
                "Moves code under `crates/codeflow-core` only.",
                "Builds the Makefile target.",
            ],
            false,
            description,
        );
        wrong.extend(wrong_cases(
            &[
                "Version `1.2/3`.",
                "Choose `and/or`.",
                "Plain 1.2/3 and and/or, e.g. for 3.1.0 or `v3.1.0`.",
                "See https://example.com/a/b.md and <https://example.com/c.md>.",
                "Links [the site](https://example.com/x.md) and [a heading](#notes).",
                "Uses Node.js against example.com.",
            ],
            true,
            description,
        ));
        assert!(wrong.is_empty(), "wrong cases:\n{}", wrong.join("\n"));
    }

    /// Review round 2 (PR 44): recognition is broad, so the advisory errs
    /// toward silence: Windows paths, local link targets with a fragment
    /// or query, a slash path in prose and common extensionless files all
    /// name a path, while a URL still does not.
    #[test]
    fn windows_paths_link_fragments_and_extensionless_files_are_paths() {
        let description = |text: &str| task_body(text, None);
        let mut wrong = wrong_cases(
            &[
                "Updates `C:\\repo\\docs\\guide.md`.",
                "Updates `docs\\guide.md`.",
                "Updates C:/repo/docs/guide.md.",
                "Updates `README`.",
                "Updates CHANGELOG.",
                "Updates [guide](docs/guide.md#usage).",
                "Updates [guide](docs/guide.md?plain=1).",
                "Moves the pages under docs/guides in place.",
                "Adds a NOTICE file and AUTHORS.",
            ],
            false,
            description,
        );
        wrong.extend(wrong_cases(
            &[
                "Links [the site](https://example.com/docs/guide.md#usage).",
                "Reads the license terms and the readme words.",
            ],
            true,
            description,
        ));
        assert!(wrong.is_empty(), "wrong cases:\n{}", wrong.join("\n"));
    }

    /// Review round 2 (PR 44): only list items, paragraphs and fenced
    /// blocks are entries, never headings, and a template placeholder is
    /// seen before inline HTML is stripped.
    #[test]
    fn headings_and_placeholders_never_fill_the_deliverables_section() {
        let section = |text: &str| task_body("Some description", Some(text));
        let mut wrong = wrong_cases(
            &[
                "### Files",
                "### Files\n\nTODO",
                "- The <output>: <path>",
                "### Files\n\n- [ ]",
                "#### Outputs\n\n- TBD",
                "- the guide: <path>",
            ],
            true,
            section,
        );
        wrong.extend(wrong_cases(
            &[
                "### Files\n\n- the guide: `docs/guide.md`",
                "### Decisions\n\nA decision record, home provisional until the docs tree is agreed.",
            ],
            false,
            section,
        ));
        assert!(wrong.is_empty(), "wrong cases:\n{}", wrong.join("\n"));
    }

    /// Review round 3 (PR 44): an inline HTML comment never changes the
    /// result. Each case is judged with and without a comment, and both
    /// must match the expected result; a real `<output>` or `<path>` token
    /// outside a comment still empties the entry.
    #[test]
    fn an_inline_comment_never_changes_the_deliverables_result() {
        let section = |text: &str| task_body("Some description", Some(text));
        let description = |text: &str| task_body(text, None);
        let pairs: [(&str, &str, bool, bool); 7] = [
            (
                "- guide: `docs/guide.md`",
                "- guide: `docs/guide.md` <!-- TODO: <path> -->",
                false,
                true,
            ),
            (
                "- the guide",
                "- the guide <!-- a\n  multi-line note -->",
                false,
                true,
            ),
            ("- TODO", "- TODO <!-- decision -> pending -->", true, true),
            ("- [ ]", "- [ ] <!-- x > y -->", true, true),
            ("- <path>", "- <path> <!-- note -->", true, true),
            (
                "- the <output>",
                "- the <output> <!-- the guide -->",
                true,
                true,
            ),
            (
                "Some description",
                "Some description <!-- edits docs/guide.md -->",
                true,
                false,
            ),
        ];
        let mut wrong = Vec::new();
        for (plain, commented, warns, in_section) in pairs {
            let body: &dyn Fn(&str) -> String = if in_section { &section } else { &description };
            wrong.extend(wrong_cases(&[plain, commented], warns, body));
        }
        assert!(wrong.is_empty(), "wrong cases:\n{}", wrong.join("\n"));
    }

    /// Review round 1 (PR 44): an empty list or checklist item, a
    /// placeholder or the template's own entry form fills nothing; a
    /// substantive entry, provisional or not, does.
    #[test]
    fn empty_and_placeholder_deliverables_fill_nothing() {
        let section = |text: &str| task_body("Some description", Some(text));
        let mut wrong = wrong_cases(
            &[
                "1.",
                "- [ ]",
                "* [x]",
                "TODO",
                "- TBD",
                "- <output>: <path>",
                "- `<output>`: `<path>`",
                "- `- <output>: <path>`",
                "-\n-\n- ...",
            ],
            true,
            section,
        );
        wrong.extend(wrong_cases(
            &[
                "- a decision record: provisional, decided by the structure review",
                "- [ ] the guide: `docs/guide.md`",
                "1. the research note, home provisional until the docs tree is agreed",
            ],
            false,
            section,
        ));
        assert!(wrong.is_empty(), "wrong cases:\n{}", wrong.join("\n"));
    }

    /// TSK-435: the Outcome template's `<who>` and `<do what>` are its own
    /// tokens; a Deliverables entry naming them, quoted or not, still fills
    /// the section.
    #[test]
    fn outcome_tokens_never_empty_a_deliverables_entry() {
        let section = |text: &str| task_body("Some description", Some(text));
        let wrong = wrong_cases(
            &[
                "- the <who> field reference: `docs/who.md`",
                "- the `<do what>` guide: `docs/guide.md`",
            ],
            false,
            section,
        );
        assert!(wrong.is_empty(), "wrong cases:\n{}", wrong.join("\n"));
    }

    /// sathyassn/codeflow#40: a complete or cancelled record never warns, so
    /// closed history stays quiet.
    #[test]
    fn a_closed_task_never_warns_about_deliverables() {
        for status in ["complete", "cancelled"] {
            let body = task_body("Some description", None);
            assert!(deliverables_warnings(status, &body).is_empty(), "{status}");
        }
    }

    /// TSK-103 AC-5: a join awaiting selection is a valid blocked record
    /// whose Blocker names the selection; anything less is an error.
    #[test]
    fn a_join_awaiting_selection_validates_only_when_held_by_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("project-management/tasks")).unwrap();
        std::fs::create_dir_all(root.join("docs/plan")).unwrap();
        std::fs::write(root.join("docs/plan/choice.md"), "# Choice\n").unwrap();
        let path = root.join("project-management/tasks/TSK-004.md");
        let record = |status: &str, reason: &str, revisit: &str, path: &str| {
            format!(
                "---\nid: TSK-004\nepic_id: EPC-001\nstandalone_reason: null\nintegration_target: main\ntitle: join\nstatus: {status}\nwork_type: feat\ndepends_on: []\nawaiting_selection: {path}\ncreated: 2026-09-27\n---\n\n# TSK-004\n\n## Blocker\n\n- reason: {reason}\n- owner: primary\n- revisit: {revisit}\n"
            )
        };
        let errors = |content: String| {
            std::fs::write(&path, content).unwrap();
            validate_task(&path, &ValidateOptions::default())
                .unwrap()
                .0
                .into_iter()
                .filter(|error| error.field == "awaiting_selection")
                .map(|error| error.message)
                .collect::<Vec<_>>()
        };
        let good = "docs/plan/choice.md";
        assert!(errors(record("blocked", "awaiting selection", good, good)).is_empty());
        assert!(errors(record("todo", "awaiting selection", good, good))[0].contains("`blocked`"));
        assert!(errors(record("blocked", "wait", good, good))[0].contains("awaiting selection"));
        assert!(
            errors(record("blocked", "awaiting selection", "later", good))[0].contains("revisit")
        );
        let missing = "docs/plan/missing.md";
        assert!(
            errors(record("blocked", "awaiting selection", missing, missing))
                .iter()
                .any(|message| message.contains("exists"))
        );
    }

    #[test]
    fn test_validate_task_missing_required_fields() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.md");
        std::fs::write(&path, "---\ntitle: hello\n---\nBody\n").unwrap();

        let opts = ValidateOptions::default();
        let (errs, _) = validate_task(&path, &opts).unwrap();
        // Required-field errors are separate from relationship/body errors.
        let missing: Vec<_> = errs
            .iter()
            .filter(|e| e.message.contains("required field"))
            .collect();
        assert_eq!(
            missing.len(),
            3,
            "Expected 3 missing-field errors: {errs:?}"
        );
    }

    #[test]
    fn test_validate_task_invalid_status() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("TSK-022.md");
        let content =
            valid_task_content().replace("status: \"in_progress\"", "status: \"INVALID\"");
        std::fs::write(&path, content).unwrap();

        let opts = ValidateOptions::default();
        let (errs, _) = validate_task(&path, &opts).unwrap();
        assert!(errs.iter().any(|e| e.field == "status"));
    }

    #[test]
    fn test_validate_task_rejects_task_branch_as_integration_target() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("TSK-022.md");
        let content = valid_task_content().replace(
            "integration_target: main",
            "integration_target: task/TSK-022-self",
        );
        std::fs::write(&path, content).unwrap();

        let opts = ValidateOptions::default();
        let (errs, _) = validate_task(&path, &opts).unwrap();
        assert!(errs.iter().any(|error| {
            error.field == "integration_target" && error.message.contains("stable non-task branch")
        }));
    }

    #[test]
    fn test_validate_task_rejects_full_object_id_as_integration_target() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("TSK-022.md");
        let content = valid_task_content().replace(
            "integration_target: main",
            "integration_target: 0123456789abcdef0123456789abcdef01234567",
        );
        std::fs::write(&path, content).unwrap();

        let opts = ValidateOptions::default();
        let (errs, _) = validate_task(&path, &opts).unwrap();
        assert!(errs.iter().any(|error| {
            error.field == "integration_target" && error.message.contains("stable non-task branch")
        }));
    }

    #[test]
    fn test_validate_task_v1_work_type_rejected() {
        // v1 used uppercase work types (FEAT); v2 uses the branch-prefix set.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("TSK-022.md");
        let content = valid_task_content().replace("work_type: \"feat\"", "work_type: \"FEAT\"");
        std::fs::write(&path, content).unwrap();

        let opts = ValidateOptions::default();
        let (errs, _) = validate_task(&path, &opts).unwrap();
        assert!(errs.iter().any(|e| e.field == "work_type"));
    }

    #[test]
    fn test_validate_task_area_prefixed_id_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("INF-TSK-022.md");
        let content = valid_task_content().replace("id: \"TSK-022\"", "id: \"INF-TSK-022\"");
        std::fs::write(&path, content).unwrap();

        let opts = ValidateOptions::default();
        let (errs, _) = validate_task(&path, &opts).unwrap();
        assert!(errs.iter().any(|e| e.field == "id"));
    }

    #[test]
    fn test_validate_task_invalid_estimate() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("TSK-022.md");
        let content = valid_task_content().replace("estimate: \"M\"", "estimate: \"HUGE\"");
        std::fs::write(&path, content).unwrap();

        let opts = ValidateOptions::default();
        let (errs, _) = validate_task(&path, &opts).unwrap();
        assert!(errs.iter().any(|e| e.field == "estimate"));
    }

    #[test]
    fn test_validate_task_acceptance_must_be_array() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("TSK-022.md");
        let content =
            valid_task_content().replace("acceptance:\n  - \"All tests pass\"", "acceptance: 42");
        std::fs::write(&path, content).unwrap();

        let opts = ValidateOptions::default();
        let (errs, _) = validate_task(&path, &opts).unwrap();
        assert!(errs.iter().any(|e| e.field == "acceptance"));
    }

    #[test]
    fn test_validate_task_template_sentinel() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.md");
        let content =
            valid_task_content().replace("title: \"Test task\"", "title: \"{PLACEHOLDER}\"");
        std::fs::write(&path, content).unwrap();

        let opts = ValidateOptions::default();
        let (errs, _) = validate_task(&path, &opts).unwrap();
        assert!(errs
            .iter()
            .any(|e| e.message.contains("template sentinel") || e.message.contains("placeholder")));
    }

    #[test]
    fn test_validate_task_missing_sections() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("TSK-022.md");
        let content = valid_task_content().replace("## Acceptance Criteria", "## Something Else");
        std::fs::write(&path, content).unwrap();

        let opts = ValidateOptions::default();
        let (errs, _) = validate_task(&path, &opts).unwrap();
        let section_errs: Vec<_> = errs.iter().filter(|e| e.field == "body").collect();
        assert_eq!(
            section_errs.len(),
            1,
            "Expected one section error: {errs:?}"
        );
        assert!(section_errs[0].message.contains("Acceptance Criteria"));
    }

    #[test]
    fn test_validate_task_custom_sections() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("TSK-022.md");
        std::fs::write(&path, valid_task_content()).unwrap();

        let opts = ValidateOptions {
            task_required_sections: vec!["## Verification".into()],
            ..Default::default()
        };
        let (errs, _) = validate_task(&path, &opts).unwrap();
        assert!(errs.iter().any(|e| e.message.contains("Verification")));
    }

    #[test]
    fn test_validate_task_filename_mismatch_fails() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wrong-name.md");
        std::fs::write(&path, valid_task_content()).unwrap();

        let opts = ValidateOptions::default();
        let (errors, _) = validate_task(&path, &opts).unwrap();
        assert!(errors.iter().any(|error| error.field == "id"));
    }

    // -- epic validation --

    /// TSK-248 AC-2: a short id, an empty reason or an empty review is an
    /// error naming the field; a well-formed entry is valid whatever commit
    /// it names, so one outside any range is never a record error.
    #[test]
    fn epic_line_adoption_validation_rejects_bad_shape_and_accepts_full_entry() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("EPC-022.md");
        let full = "a".repeat(40);
        // (value, the field the error must name, or None when valid)
        for (entry, named) in [
            ("[]".to_string(), None),
            (
                "wrong".to_string(),
                Some("line_adoptions must be a YAML list"),
            ),
            ("[{}]".to_string(), Some("line_adoptions[0].commit")),
            (
                "[{commit: abc, reason: repair, review: pr}]".to_string(),
                Some("line_adoptions[0].commit must be a full 40-hex commit id"),
            ),
            (
                format!("[{{commit: '{full}', reason: '', review: pr}}]"),
                Some("line_adoptions[0].reason"),
            ),
            (
                format!("[{{commit: '{full}', reason: repair, review: '  '}}]"),
                Some("line_adoptions[0].review"),
            ),
            (
                format!("[{{commit: '{full}', reason: repair, review: pr}}]"),
                None,
            ),
        ] {
            let content = valid_epic_content().replacen(
                "---\n",
                &format!("---\nline_adoptions: {entry}\n"),
                1,
            );
            std::fs::write(&path, content).unwrap();
            let (errors, _) = validate_epic(&path, &ValidateOptions::default()).unwrap();
            match named {
                None => assert!(errors.is_empty(), "{entry}: {errors:?}"),
                Some(field) => assert!(
                    errors
                        .iter()
                        .any(|e| e.field == "line_adoptions" && e.message.contains(field)),
                    "{entry}: expected {field}: {errors:?}"
                ),
            }
        }
    }

    /// TSK-1286: an epic's `parent_line` is null or an exact epic line name
    /// other than the epic's own; a task record never carries it.
    #[test]
    fn parent_line_validation_accepts_only_another_epics_exact_line() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("EPC-022.md");
        // (value, a text the parent_line error must hold, or None when valid)
        for (value, named) in [
            ("null", None),
            ("integration/EPC-001-outcome", None),
            ("integration/EPC-022-own", Some("own line")),
            (
                "origin/integration/EPC-001-outcome",
                Some("not an integration line"),
            ),
            ("EPC-001", Some("not an integration line")),
            ("integration/outcome", Some("names no epic")),
            ("integration/EPC-001-", Some("has no slug")),
            (
                "'integration/EPC-001-bad name'",
                Some("not a valid branch name"),
            ),
            ("integration/EPC-001-a..b", Some("not a valid branch name")),
            (
                "[integration/EPC-001-outcome]",
                Some("must be an epic line name"),
            ),
        ] {
            let content =
                valid_epic_content().replacen("---\n", &format!("---\nparent_line: {value}\n"), 1);
            std::fs::write(&path, content).unwrap();
            let (errors, _) = validate_epic(&path, &ValidateOptions::default()).unwrap();
            match named {
                None => assert!(errors.is_empty(), "{value}: {errors:?}"),
                Some(text) => assert!(
                    errors
                        .iter()
                        .any(|e| e.field == "parent_line" && e.message.contains(text)),
                    "{value}: expected {text}: {errors:?}"
                ),
            }
        }
        let task = dir.path().join("TSK-022.md");
        for (value, refused) in [("integration/EPC-001-outcome", true), ("null", false)] {
            let content =
                valid_task_content().replacen("---\n", &format!("---\nparent_line: {value}\n"), 1);
            std::fs::write(&task, content).unwrap();
            let (errors, _) = validate_task(&task, &ValidateOptions::default()).unwrap();
            assert_eq!(
                errors.iter().any(|e| e.field == "parent_line"
                    && e.message.contains("only an epic record declares")),
                refused,
                "{value}: {errors:?}"
            );
        }
    }

    /// TSK-1838: an epic's `place` is a whole number or absent; a task never
    /// carries `place`; an open task's `first` mark holds by, reason and a
    /// UTC time; a closed task's mark has ended and is not judged. Another
    /// value warns, since 4.3.1 read neither key.
    #[test]
    fn order_fields_validate_place_on_epics_and_the_first_mark_on_open_tasks() {
        let dir = tempfile::tempdir().unwrap();
        let epic = dir.path().join("EPC-022.md");
        for (value, noted) in [
            ("1", false),
            ("1000000", false),
            ("Copenhagen", true),
            ("null", false),
            ("0", true),
            ("1000001", true),
            ("-1", true),
            ("\"2\"", true),
            ("1.5", true),
        ] {
            let content =
                valid_epic_content().replacen("---\n", &format!("---\nplace: {value}\n"), 1);
            std::fs::write(&epic, content).unwrap();
            let (errors, warnings) = validate_epic(&epic, &ValidateOptions::default()).unwrap();
            assert_eq!(
                warnings.iter().any(|w| w.field == "place"),
                noted,
                "{value}: {warnings:?}"
            );
            assert!(errors.iter().all(|e| e.field != "place"), "{errors:?}");
        }
        let task = dir.path().join("TSK-022.md");
        let good = "{by: ana, reason: outage, at: \"2026-12-27T15:04:05Z\"}";
        for (status, field, value, noted) in [
            ("in_progress", "first", "true", true),
            ("in_progress", "place", "2", true),
            ("in_progress", "first", good, false),
            (
                "in_progress",
                "first",
                "{by: ana, at: \"2026-12-27T15:04:05Z\"}",
                true,
            ),
            (
                "in_progress",
                "first",
                "{by: ana, reason: outage, at: yesterday}",
                true,
            ),
            ("complete", "first", "{by: ana}", false),
            ("cancelled", "first", "{by: ana}", false),
        ] {
            let content = valid_task_content()
                .replacen(
                    "status: \"in_progress\"",
                    &format!("status: \"{status}\""),
                    1,
                )
                .replacen("---\n", &format!("---\n{field}: {value}\n"), 1);
            std::fs::write(&task, content).unwrap();
            let (errors, warnings) = validate_task(&task, &ValidateOptions::default()).unwrap();
            assert!(errors.iter().all(|e| e.field != field), "{errors:?}");
            assert_eq!(
                warnings.iter().any(|w| w.field == field),
                noted,
                "{status} {field}: {value}: {warnings:?}"
            );
        }
    }

    /// TSK-1838: the old `priority` field is out. An old record that still
    /// has it, with any value, stays valid, and its value is not checked.
    #[test]
    fn an_old_priority_field_is_neither_required_nor_checked() {
        let dir = tempfile::tempdir().unwrap();
        let task = dir.path().join("TSK-022.md");
        let epic = dir.path().join("EPC-022.md");
        for value in ["\"high\"", "\"urgent-ish\"", "7"] {
            std::fs::write(
                &task,
                valid_task_content().replace("priority: \"high\"", &format!("priority: {value}")),
            )
            .unwrap();
            let (errors, _) = validate_task(&task, &ValidateOptions::default()).unwrap();
            assert!(
                errors.iter().all(|e| e.field != "priority"),
                "{value}: {errors:?}"
            );
            std::fs::write(
                &epic,
                valid_epic_content().replace("priority: \"high\"", &format!("priority: {value}")),
            )
            .unwrap();
            let (errors, _) = validate_epic(&epic, &ValidateOptions::default()).unwrap();
            assert!(
                errors.iter().all(|e| e.field != "priority"),
                "{value}: {errors:?}"
            );
        }
    }

    #[test]
    fn test_validate_epic_valid() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("EPC-022.md");
        std::fs::write(&path, valid_epic_content()).unwrap();

        let opts = ValidateOptions::default();
        let (errs, warns) = validate_epic(&path, &opts).unwrap();
        assert!(errs.is_empty(), "Expected no errors, got: {errs:?}");
        assert!(warns.is_empty(), "Expected no warnings, got: {warns:?}");
    }

    #[test]
    fn test_validate_epic_missing_fields() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.md");
        std::fs::write(&path, "---\ntitle: hello\n---\nBody\n").unwrap();

        let opts = ValidateOptions::default();
        let (errs, _) = validate_epic(&path, &opts).unwrap();
        // Required-field errors are separate from body errors.
        let missing: Vec<_> = errs
            .iter()
            .filter(|e| e.message.contains("required field"))
            .collect();
        assert_eq!(
            missing.len(),
            3,
            "Expected 3 missing-field errors: {errs:?}"
        );
    }

    #[test]
    fn test_validate_epic_invalid_id() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.md");
        let content = valid_epic_content().replace("id: \"EPC-022\"", "id: \"invalid\"");
        std::fs::write(&path, content).unwrap();

        let opts = ValidateOptions::default();
        let (errs, _) = validate_epic(&path, &opts).unwrap();
        assert!(errs.iter().any(|e| e.field == "id"));
    }

    #[test]
    fn test_validate_epic_area_prefixed_id_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("INF-EPC-022.md");
        let content = valid_epic_content().replace("id: \"EPC-022\"", "id: \"INF-EPC-022\"");
        std::fs::write(&path, content).unwrap();

        let opts = ValidateOptions::default();
        let (errs, _) = validate_epic(&path, &opts).unwrap();
        assert!(errs.iter().any(|e| e.field == "id"));
    }

    #[test]
    fn test_validate_epic_invalid_status() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.md");
        let content = valid_epic_content().replace("status: \"in_progress\"", "status: \"BAD\"");
        std::fs::write(&path, content).unwrap();

        let opts = ValidateOptions::default();
        let (errs, _) = validate_epic(&path, &opts).unwrap();
        assert!(errs.iter().any(|e| e.field == "status"));
    }

    #[test]
    fn test_validate_epic_missing_sections() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("EPC-022.md");
        let content = valid_epic_content().replace("## Summary", "## Intro");
        std::fs::write(&path, content).unwrap();

        let opts = ValidateOptions::default();
        let (errs, _) = validate_epic(&path, &opts).unwrap();
        assert!(errs.iter().any(|e| e.message.contains("Summary")));
    }

    #[test]
    fn complete_workgraph_rejects_duplicate_identity_across_layouts() {
        let dir = tempfile::tempdir().unwrap();
        let pm = dir.path().join("project-management");
        std::fs::create_dir_all(pm.join("epics/EPC-022")).unwrap();
        std::fs::create_dir_all(pm.join("specs")).unwrap();
        std::fs::create_dir_all(pm.join("tasks")).unwrap();
        std::fs::write(pm.join("epics/EPC-022.md"), valid_epic_content()).unwrap();
        std::fs::write(pm.join("epics/EPC-022/EPC-022.md"), valid_epic_content()).unwrap();

        let report = validate_workgraph(dir.path());
        assert!(!report.is_clean());
        assert!(report.issues.iter().any(|issue| {
            issue.contains("duplicate work id EPC-022")
                && issue.contains("project-management/epics/EPC-022.md")
                && issue.contains("project-management/epics/EPC-022/EPC-022.md")
        }));
    }

    // -- helpers --

    #[test]
    fn test_filename_match_warning() {
        let mut data = HashMap::new();
        data.insert(
            "format_id".to_string(),
            serde_yaml::Value::String("TSK-001-001".into()),
        );
        let (_, errors, _) = canonical_identity(
            Path::new("wrong-name.md"),
            &data,
            is_valid_task_format_id,
            "TSK-NNN",
        );
        assert!(!errors.is_empty());
    }

    #[test]
    fn test_get_string_field_null() {
        let mut data = HashMap::new();
        data.insert("key".to_string(), serde_yaml::Value::String("null".into()));
        assert!(get_string_field(&data, "key").is_empty());
    }

    #[test]
    fn test_get_string_field_tilde() {
        let mut data = HashMap::new();
        data.insert("key".to_string(), serde_yaml::Value::String("~".into()));
        assert!(get_string_field(&data, "key").is_empty());
    }

    #[test]
    fn test_is_field_empty_variants() {
        let mut data = HashMap::new();
        data.insert("null_field".to_string(), serde_yaml::Value::Null);
        data.insert("empty_seq".to_string(), serde_yaml::Value::Sequence(vec![]));
        data.insert("filled".to_string(), serde_yaml::Value::String("x".into()));
        assert!(is_field_empty(&data, "null_field"));
        assert!(is_field_empty(&data, "empty_seq"));
        assert!(is_field_empty(&data, "absent"));
        assert!(!is_field_empty(&data, "filled"));
    }

    fn spec_errors(status: &str, extra: &str, open_section: &str) -> Vec<ValidationError> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("SPC-001.md");
        std::fs::write(
            &path,
            format!(
                "---\nid: SPC-001\ntitle: \"contract\"\nstatus: {status}\n{extra}---\n\n\
                 # SPC-001\n\n## Summary\n\nS.\n\n## Behavior\n\nB.\n\n\
                 ## Open questions\n\n{open_section}\n"
            ),
        )
        .unwrap();
        validate_spec(&path, &ValidateOptions::default()).unwrap().0
    }

    #[test]
    fn open_questions_come_from_the_structured_field() {
        let open = "open_questions:\n  - \"Which channel is authoritative?\"\n";
        assert!(spec_errors("draft", open, "").is_empty());
        let approved = spec_errors("approved", open, "");
        assert!(
            approved.iter().any(|e| e.field == "open_questions"
                && e.message
                    .contains("still open: Which channel is authoritative?")),
            "{approved:?}"
        );
        assert!(!spec_errors("implemented", open, "").is_empty());
        assert!(spec_errors("approved", "open_questions: []\n", "").is_empty());
    }

    #[test]
    fn an_existing_spec_without_the_field_stays_readable() {
        // Reads stay compatible: a spec written before the field existed
        // validates as it did, whatever its status. Approving a spec without
        // the list is refused by the lifecycle judge, not here.
        for status in ["draft", "approved", "implemented"] {
            let errors = spec_errors(status, "", "None.");
            assert!(errors.is_empty(), "{status}: {errors:?}");
        }
        // The prose is context and is never parsed, in either direction.
        assert!(spec_errors("approved", "open_questions: []\n", "Settled? Yes.").is_empty());
    }

    #[test]
    fn a_malformed_open_questions_value_is_an_error() {
        for bad in [
            "open_questions:\n",
            "open_questions: null\n",
            "open_questions: \"one question\"\n",
            "open_questions: [1]\n",
            "open_questions: [\"\"]\n",
            "open_questions: {a: b}\n",
        ] {
            let errors = spec_errors("draft", bad, "");
            assert!(
                errors
                    .iter()
                    .any(|e| e.field == "open_questions" && e.message.contains("must be a list")),
                "{bad:?}: {errors:?}"
            );
        }
    }

    // -- enum consts stay in lockstep with the model enums --

    #[test]
    fn test_task_status_values_match_models() {
        for s in TASK_STATUS_VALUES {
            assert!(
                TaskStatus::from_str(s).is_ok(),
                "validate const '{s}' must parse as models::TaskStatus"
            );
        }
    }

    #[test]
    fn test_epic_status_values_match_models() {
        for s in EPIC_STATUS_VALUES {
            assert!(
                EpicStatus::from_str(s).is_ok(),
                "validate const '{s}' must parse as models::EpicStatus"
            );
        }
    }
}
