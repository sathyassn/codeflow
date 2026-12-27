//! Enforcement-path protection for native file-edit tools.
//! Native Grok captures, a documented Codex schema, and synthetic path edge cases.

use std::collections::BTreeSet;
use std::fmt;
use std::path::{Component, Path, PathBuf};

use serde_json::{Map, Value};

use super::{PolicyLevel, Violation};
use crate::security::actions;
use crate::security::pattern::{
    match_extended_glob, GlobMatch, MAX_GLOB_PATH_BYTES, PATH_PAST_BOUND,
};

/// An input which the edit guard cannot safely interpret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditError(pub String);

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for EditError {}

/// Target metadata only. Content never participates in enforcement-path matching.
#[derive(Debug, PartialEq, Eq)]
pub struct EditRequest {
    pub cwd: Option<PathBuf>,
    pub paths: Vec<PathBuf>,
    /// A Claude Code file tool made the call, so `CLAUDE_PROJECT_DIR` is this
    /// session's. A seat of another harness can inherit the variable.
    pub claude: bool,
    /// The input names the subagent that made the call (`agent_id`).
    pub subagent: bool,
}

/// Runtime authority supplied by the CLI adapter, never by `tool_input`.
/// `cwd`, `root`, `home`, and `git_common_dir`, when present, must be absolute.
pub struct EditContext<'a> {
    pub cwd: &'a Path,
    pub root: &'a Path,
    pub home: &'a Path,
    pub git_common_dir: Option<&'a Path>,
    pub level: PolicyLevel,
}

/// Parse explicitly supported hook forms. Unknown tools are outside this hook.
/// Grok edit forms have native captures; Codex still awaits native qualification.
///
/// # Errors
/// Returns an error for malformed or ambiguous supported edit payloads.
pub fn parse_payload(input: &str) -> Result<Option<EditRequest>, EditError> {
    let value: Value = serde_json::from_str(input).map_err(|e| EditError(e.to_string()))?;
    let object = value
        .as_object()
        .ok_or_else(|| EditError("expected hook object".into()))?;
    for field in ["toolInputTruncated", "tool_input_truncated"] {
        if object.get(field) == Some(&Value::Bool(true)) {
            return Err(EditError(format!(
                "{field} is true; cannot inspect a truncated edit input"
            )));
        }
    }
    let tool = alias(object, &["tool_name", "toolName"])?
        .and_then(Value::as_str)
        .ok_or_else(|| EditError("tool_name must be a string".into()))?;
    // `MultiEdit` and `NotebookEdit` are the other Claude Code tools that
    // write a file. The shipped hook entries send all four Claude tools
    // (`Edit`, `MultiEdit`, `Write` and `NotebookEdit`) to this guard; an
    // older settings file that sends fewer is reported by doctor, and a call
    // that reaches the guard under any of the four names gets the same check.
    if !matches!(
        tool,
        "apply_patch"
            | "write"
            | "search_replace"
            | "Write"
            | "Edit"
            | "MultiEdit"
            | "NotebookEdit"
    ) {
        return Ok(None);
    }
    let cwd = match object.get("cwd") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if !s.is_empty() => Some(PathBuf::from(s)),
        _ => {
            return Err(EditError(
                "cwd must be a nonempty string when present".into(),
            ))
        }
    };
    let input = alias(object, &["tool_input", "toolInput"])?
        .ok_or_else(|| EditError("edit call has no tool_input".into()))?;
    let paths = if tool == "apply_patch" {
        let patch = match input {
            Value::String(s) => s.as_str(),
            Value::Object(fields) => alias(fields, &["command", "patch", "input"])?
                .and_then(Value::as_str)
                .ok_or_else(|| EditError("apply_patch input must carry patch text".into()))?,
            _ => {
                return Err(EditError(
                    "apply_patch input must be patch text or an object".into(),
                ))
            }
        };
        patch_paths(patch)?
    } else {
        let fields = input
            .as_object()
            .ok_or_else(|| EditError("file edit input must be an object".into()))?;
        let path = alias(fields, &["file_path", "filePath", "path", "notebook_path"])?
            .and_then(Value::as_str)
            .ok_or_else(|| EditError("file edit input must name its path".into()))?;
        vec![checked_path(path)?]
    };
    Ok(Some(EditRequest {
        cwd,
        paths,
        // Grok's payload carries `hookEventName`, whatever the tool's name.
        claude: matches!(tool, "Write" | "Edit" | "MultiEdit" | "NotebookEdit")
            && !object.contains_key("hookEventName"),
        subagent: object
            .get("agent_id")
            .and_then(Value::as_str)
            .is_some_and(|id| !id.is_empty()),
    }))
}

// Refuse conflicting aliases: choosing the first can inspect a different target
// from the one the harness executes. Equal duplicate aliases are harmless.
fn alias<'a>(
    object: &'a Map<String, Value>,
    names: &[&str],
) -> Result<Option<&'a Value>, EditError> {
    let mut selected = None;
    for name in names {
        if let Some(value) = object.get(*name) {
            if selected.is_some_and(|old| old != value) {
                return Err(EditError(format!(
                    "conflicting aliases: {}",
                    names.join(", ")
                )));
            }
            selected = Some(value);
        }
    }
    Ok(selected)
}

fn checked_path(path: &str) -> Result<PathBuf, EditError> {
    if path.is_empty() || path.contains('\0') {
        return Err(EditError(
            "edit target must be nonempty and contain no NUL".into(),
        ));
    }
    Ok(PathBuf::from(path))
}

/// Extract every native apply-patch operation target, including rename sources
/// and destinations. Hunk content is not searched for strings resembling paths.
fn patch_paths(patch: &str) -> Result<Vec<PathBuf>, EditError> {
    // Native apply_patch accepts LF and CRLF records. Match that grammar
    // explicitly so a CRLF header still names the path the tool will edit.
    let mut lines = patch.split_inclusive('\n').map(|record| {
        record
            .strip_suffix("\r\n")
            .or_else(|| record.strip_suffix('\n'))
            .unwrap_or(record)
    });
    if lines.next() != Some("*** Begin Patch") {
        return Err(EditError("patch has no Begin Patch marker".into()));
    }
    let mut paths = Vec::new();
    let mut may_move = false;
    let mut ended = false;
    for line in lines {
        if ended {
            if !line.is_empty() {
                return Err(EditError("content follows End Patch".into()));
            }
            continue;
        }
        if line == "*** End Patch" {
            ended = true;
            continue;
        }
        if let Some(path) = line.strip_prefix("*** Update File: ") {
            paths.push(checked_path(path)?);
            may_move = true;
        } else if let Some(path) = line
            .strip_prefix("*** Add File: ")
            .or_else(|| line.strip_prefix("*** Delete File: "))
        {
            paths.push(checked_path(path)?);
            may_move = false;
        } else if let Some(path) = line.strip_prefix("*** Move to: ") {
            if !may_move {
                return Err(EditError(
                    "Move to must immediately follow Update File".into(),
                ));
            }
            paths.push(checked_path(path)?);
            may_move = false;
        } else {
            if paths.is_empty() || (line.starts_with("*** ") && line != "*** End of File") {
                return Err(EditError("unrecognized patch operation".into()));
            }
            may_move = false;
        }
    }
    if !ended || paths.is_empty() {
        return Err(EditError("patch is incomplete or names no files".into()));
    }
    Ok(paths)
}

/// Shared entry for interpreter literal references. It does not read file
/// contents. An absent home or uninspectable path is explicit uncertainty,
/// never proof that the path is ordinary. Policy handling stays with the caller.
pub(crate) fn enforcement_path(
    path: &str,
    cwd: &Path,
    root: &Path,
    home: Option<&Path>,
) -> Result<bool, String> {
    let home = home.ok_or_else(|| "cannot resolve the home for enforcement paths".to_string())?;
    let repo = super::RepoInfo::discover(root)?;
    let ctx = EditContext {
        cwd,
        root,
        home,
        git_common_dir: repo.as_ref().map(|repo| repo.common_dir.as_path()),
        level: PolicyLevel::Block,
    };
    let request = EditRequest {
        cwd: None,
        paths: vec![checked_path(path).map_err(|e| e.to_string())?],
        claude: false,
        subagent: false,
    };
    // A shell startup file refuses under its own rule; it is not an
    // enforcement path, so the interpreter check must not call it one.
    evaluate(&request, &ctx)
        .map(|violations| {
            violations
                .iter()
                .any(|v| v.rule != crate::security::startup::RULE)
        })
        .map_err(|e| e.to_string())
}

pub(super) fn absolute_target(path: &Path, cwd: &Path, home: &Path) -> PathBuf {
    if let Ok(relative) = path.strip_prefix("~") {
        return home.join(relative);
    }
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    }
}

/// Return a policy finding per refused target, with the existing rule and remedy.
/// Errors must remain distinct from an allowed edit at the hook adapter boundary.
///
/// # Errors
/// Returns an error when the context or a target cannot be resolved safely.
pub fn evaluate(request: &EditRequest, ctx: &EditContext<'_>) -> Result<Vec<Violation>, EditError> {
    let cwd = request.cwd.as_deref().unwrap_or(ctx.cwd);
    for path in [cwd, ctx.root, ctx.home]
        .into_iter()
        .chain(ctx.git_common_dir)
    {
        if !path.is_absolute() {
            return Err(EditError(format!(
                "edit context must be absolute: {}",
                path.display()
            )));
        }
    }
    let protected = if ctx.level.is_active() {
        enforcement_patterns(ctx)?
    } else {
        Vec::new()
    };
    let mut seen = BTreeSet::new();
    let mut violations = Vec::new();
    let startup = crate::security::startup::StartupEnv::with_home_at(ctx.home, cwd);
    for path in &request.paths {
        let absolute = absolute_target(path, cwd, ctx.home);
        // First, so a path past the bound reads nothing on disk (TSK-1258).
        let lexical = normalized(&absolute, false)?;
        // Shell startup files refuse whatever the integrity level (TSK-242).
        if let Some(file) = crate::security::startup::class_target(&absolute, &startup) {
            violations.push(Violation::always_blocking(
                crate::security::startup::RULE,
                format!("file edit targets the shell startup file `{file}`"),
                crate::security::startup::SANCTIONED,
            ));
        }
        let resolved = normalized(&absolute, true)?;
        for candidate in [&lexical, &resolved] {
            let text = path_text(candidate)?;
            let authority = repository_authority_target(candidate, ctx.root, false);
            let enforcement = ctx.level.is_active()
                && !authority
                && repository_enforcement_target(candidate, ctx.root, false).map_err(EditError)?;
            let mut covered = false;
            if ctx.level.is_active() && !authority {
                for pattern in &protected {
                    if covers(&text, pattern)? {
                        covered = true;
                        break;
                    }
                }
            }
            if (authority || (ctx.level.is_active() && (covered || enforcement)))
                && seen.insert(lexical.clone())
            {
                violations.push(Violation::new(
                    "git.hook_integrity",
                    if authority {
                        PolicyLevel::Block
                    } else {
                        ctx.level
                    },
                    format!(
                        "file edit targets the enforcement path `{}`",
                        lexical.display()
                    ),
                    crate::remedy::HOOK_INTEGRITY.remedy(),
                ));
            }
        }
    }
    // Saved shell state refuses whatever the integrity level, after every
    // other finding (TSK-1461).
    let places = crate::security::startup::saved_state::Places::with_home_at(ctx.home, cwd);
    for path in &request.paths {
        let absolute = absolute_target(path, cwd, ctx.home);
        violations.extend(crate::security::startup::saved_state::edit_target(
            &absolute, &places,
        ));
    }
    Ok(violations)
}

fn enforcement_patterns(ctx: &EditContext<'_>) -> Result<Vec<String>, EditError> {
    let mut result = BTreeSet::new();
    let mut reduced = BTreeSet::new();
    for rule in &actions::table().claude_edit_denies {
        let pattern = rule
            .strip_prefix("Edit(")
            .and_then(|s| s.strip_suffix(')'))
            .ok_or_else(|| EditError(format!("invalid enforcement pattern: {rule}")))?;
        let (base, relative) = if let Some(relative) = pattern.strip_prefix("~/") {
            (ctx.home, relative)
        } else if let Some(relative) = pattern.strip_prefix('/') {
            (ctx.root, relative)
        } else {
            return Err(EditError(format!(
                "enforcement pattern has no supported anchor: {rule}"
            )));
        };
        for resolve in [false, true] {
            // A linked worktree's .git is a file, not a directory. Keep its
            // lexical spelling below, and resolve real Git paths through the
            // supplied common dir instead of failing every unrelated edit.
            if resolve
                && base == ctx.root
                && relative.starts_with(".git/")
                && ctx.git_common_dir.is_some()
                && {
                    let marker = ctx.root.join(".git");
                    let unreadable =
                        |error| EditError(format!("cannot inspect Git marker: {error}"));
                    !crate::absence::proven_absent(&marker).map_err(unreadable)?
                        && std::fs::metadata(&marker).map_err(unreadable)?.is_file()
                }
            {
                continue;
            }
            // Patterns name literal enforcement directories followed by globs.
            // Resolve their literal prefix as well, so a protected directory or
            // file which is a symlink cannot be edited through its other spelling.
            match resolved_pattern(base, relative, resolve) {
                Ok(pattern) => {
                    result.insert(pattern);
                }
                Err(error) if resolve => {
                    reduced.insert(error.to_string());
                }
                Err(error) => return Err(error),
            }
        }
        if base == ctx.root {
            if let (Some(common), Some(relative)) =
                (ctx.git_common_dir, relative.strip_prefix(".git/"))
            {
                for resolve in [false, true] {
                    match resolved_pattern(common, relative, resolve) {
                        Ok(pattern) => {
                            result.insert(pattern);
                        }
                        Err(error) if resolve => {
                            reduced.insert(error.to_string());
                        }
                        Err(error) => return Err(error),
                    }
                }
            }
        }
    }
    if !reduced.is_empty() {
        eprintln!(
            "codeflow edit-guard: reduced alias coverage; lexical enforcement remains active: {}",
            // The reasons quote checkout paths (TSK-388).
            crate::git::display_message(&reduced.into_iter().collect::<Vec<_>>().join("; "))
        );
    }
    Ok(result.into_iter().collect())
}

fn resolved_pattern(base: &Path, relative: &str, resolve: bool) -> Result<String, EditError> {
    let parts: Vec<_> = relative.split('/').collect();
    let split = parts
        .iter()
        .position(|p| p.contains(['*', '?', '[']))
        .unwrap_or(parts.len());
    let mut literal = base.to_path_buf();
    for part in &parts[..split] {
        literal.push(part);
    }
    let literal = normalized(&literal, resolve)?;
    let mut pattern = path_text(&literal)?;
    for part in &parts[split..] {
        if !pattern.ends_with('/') {
            pattern.push('/');
        }
        pattern.push_str(part);
    }
    Ok(pattern)
}

/// Whether `pattern` covers `path`. A match that cannot finish inside the
/// glob matcher's bound is an error naming the bound, so the edit is refused
/// with its cause (TSK-1258) and never allowed.
fn covers(path: &str, pattern: &str) -> Result<bool, EditError> {
    match match_extended_glob(path, pattern) {
        GlobMatch::Match => Ok(true),
        GlobMatch::Unbounded(cause) => Err(EditError(format!(
            "cannot check the edit path against the protected paths: {cause}"
        ))),
        GlobMatch::NoMatch => Ok(pattern
            .strip_suffix("/**")
            .is_some_and(|parent| path == parent)),
    }
}

// OS text rule (issue 79, `docs/architecture.md`): kept strict. The rules that
// protect a path are text globs, and this text decides whether an edit is
// refused, so a path that is not valid UTF-8 is refused instead of matched
// by a lossy spelling that might miss the protected pattern.
fn path_text(path: &Path) -> Result<String, EditError> {
    path.to_str()
        .ok_or_else(|| EditError("non-UTF-8 enforcement path".into()))?;
    Ok(crate::portable_path::slashed(path))
}

/// The entries of one directory: each name and its case-folded, normalized
/// spelling (`None` for a name that is not UTF-8).
#[cfg(target_os = "macos")]
type FoldedEntries = std::rc::Rc<Vec<(std::ffi::OsString, Option<String>)>>;

/// A directory's identity and change times (device, inode, modification and
/// status change seconds and nanoseconds), read before its listing.
#[cfg(target_os = "macos")]
type DirectoryStamp = (u64, u64, i64, i64, i64, i64);

/// A listing is kept only when its directory last changed more than this
/// many seconds before it was read, which covers every timestamp granularity
/// the guard meets (1 s on HFS+ and network volumes, 2 s on FAT).
#[cfg(target_os = "macos")]
const KEPT_LISTING_MARGIN_SECS: i64 = 3;

#[cfg(target_os = "macos")]
type DirectoryListings = std::collections::HashMap<PathBuf, (DirectoryStamp, FoldedEntries)>;

#[cfg(target_os = "macos")]
thread_local! {
    /// Directory listings read for case recovery (TSK-1275), present only
    /// while a [`RepoFactsScope`] is open and dropped with it. Every sibling
    /// checkout under one `.worktrees/` folder resolves through the same
    /// parent, so listing it once per lookup made one guard call quadratic in
    /// the number of checkouts. Outside a scope every lookup lists afresh.
    static DIRECTORY_ENTRIES: std::cell::RefCell<Option<DirectoryListings>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(all(test, target_os = "macos"))]
thread_local! {
    /// How many times [`directory_entries`] read a directory.
    static DIRECTORY_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(target_os = "macos")]
fn fold_name(name: &str) -> String {
    use unicode_normalization::UnicodeNormalization as _;
    name.nfc().collect::<String>().to_lowercase()
}

/// The entries of `parent`. With `fresh` false, a listing kept in this
/// [`RepoFactsScope`] answers while the directory's identity and change
/// times read the same as when it was listed. A listing is kept only once
/// the directory has settled (see [`KEPT_LISTING_MARGIN_SECS`]), a failed
/// listing is never kept, and nothing is kept between invocations.
#[cfg(target_os = "macos")]
fn directory_entries(parent: &Path, fresh: bool) -> Result<FoldedEntries, String> {
    use std::os::unix::fs::MetadataExt;
    // Taken before the listing: an entry added, removed or renamed afterwards
    // changes the directory's times, so the kept listing is not used again.
    let now = std::fs::symlink_metadata(parent)
        .map(|m| {
            (
                m.dev(),
                m.ino(),
                m.mtime(),
                m.mtime_nsec(),
                m.ctime(),
                m.ctime_nsec(),
            )
        })
        .map_err(|e| format!("cannot inspect directory {}: {e}", parent.display()))?;
    if !fresh {
        let kept = DIRECTORY_ENTRIES.with(|cache| {
            cache
                .borrow()
                .as_ref()
                .and_then(|listings| listings.get(parent).cloned())
        });
        if let Some((stamp, entries)) = kept {
            if stamp == now {
                return Ok(entries);
            }
        }
    }
    // Racy timestamps, as git treats them: a directory changed within the
    // timestamp granularity before this read could change again under the
    // same stamp. Such a listing is used once and never kept, so a kept
    // listing always predates the directory's last change by more than a
    // tick, and any later change moves the stamp.
    let settled = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| i64::try_from(elapsed.as_secs()).ok())
        .is_some_and(|secs| secs - now.2.max(now.4) > KEPT_LISTING_MARGIN_SECS);
    #[cfg(test)]
    DIRECTORY_READS.with(|reads| reads.set(reads.get() + 1));
    let mut listed = Vec::new();
    for entry in std::fs::read_dir(parent)
        .map_err(|e| format!("cannot read directory {}: {e}", parent.display()))?
    {
        let entry = entry.map_err(|e| format!("cannot read directory entry: {e}"))?;
        let name = entry.file_name();
        let folded = name.to_str().map(fold_name);
        listed.push((name, folded));
    }
    let listed = std::rc::Rc::new(listed);
    if settled {
        DIRECTORY_ENTRIES.with(|cache| {
            if let Some(listings) = cache.borrow_mut().as_mut() {
                listings.insert(parent.to_path_buf(), (now, listed.clone()));
            }
        });
    }
    Ok(listed)
}

// APFS realpath retains the caller's case. Recover the directory entry's
// spelling only when its identity matches, so suffix rules stay precise.
#[cfg(target_os = "macos")]
pub(crate) fn normalize_case(
    path: &mut PathBuf,
    metadata: &std::fs::Metadata,
) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    let Some(parent) = path.parent() else {
        return Ok(());
    };
    let Some(name) = path.file_name() else {
        return Ok(());
    };
    // The requested name is folded once; a name that is not UTF-8 matches
    // only by ASCII case, as before (TSK-1275).
    let requested = name.to_str().map(fold_name);
    // A kept listing that does not yield the entry is read again once, so a
    // stale listing can only cost time, never change an answer.
    for fresh in [false, true] {
        let entries = directory_entries(parent, fresh)?;
        for (entry_name, folded) in entries.iter() {
            let same_name = entry_name
                .as_encoded_bytes()
                .eq_ignore_ascii_case(name.as_encoded_bytes())
                || folded
                    .as_ref()
                    .zip(requested.as_ref())
                    .is_some_and(|(actual, wanted)| actual == wanted);
            if same_name {
                let entry_path = parent.join(entry_name);
                let candidate = match std::fs::symlink_metadata(&entry_path) {
                    Ok(candidate) => candidate,
                    // An entry gone since the kept listing was read: read again.
                    Err(e) if !fresh && e.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(e) => return Err(format!("cannot inspect {}: {e}", entry_path.display())),
                };
                if candidate.dev() == metadata.dev() && candidate.ino() == metadata.ino() {
                    *path = entry_path;
                    return Ok(());
                }
            }
        }
    }
    Err(format!(
        "cannot recover directory entry spelling for {}",
        path.display()
    ))
}

// Windows names one entry by its long name, an 8.3 short name (`RUNNER~1`)
// and any letter case; a harness cwd and git's paths often differ in that
// way. The canonical path names it once, in the plain drive form git writes.
#[cfg(windows)]
pub(crate) fn normalize_case(
    path: &mut PathBuf,
    _metadata: &std::fs::Metadata,
) -> Result<(), String> {
    *path = crate::portable_path::canonicalize(&*path)
        .map_err(|e| format!("cannot resolve {}: {e}", path.display()))?;
    Ok(())
}

#[cfg(not(any(target_os = "macos", windows)))]
#[allow(clippy::unnecessary_wraps)] // The shared interface propagates platform-specific read failures.
pub(crate) fn normalize_case(
    _path: &mut PathBuf,
    _metadata: &std::fs::Metadata,
) -> Result<(), String> {
    Ok(())
}

// Resolve one component at a time. Lexically deleting `alias/..` before
// following `alias` is wrong when alias is a symlink into another directory.
// Missing suffixes are kept, so adding a new file beneath an existing symlink
// is judged against that symlink's destination. A suffix that cannot exist
// (beneath a file, or a name the platform refuses, such as Windows `*` or
// `"`) is kept the same way. Broken links and permissions are errors, not an
// implicit allow.
pub(crate) fn normalized(path: &Path, resolve: bool) -> Result<PathBuf, EditError> {
    let key = (path.to_path_buf(), resolve);
    if let Some(cached) = NORMALIZED.with(|cache| {
        cache
            .borrow()
            .as_ref()
            .and_then(|paths| paths.get(&key).cloned())
    }) {
        return cached;
    }
    let result = normalize_uncached(path, resolve);
    NORMALIZED.with(|cache| {
        if let Some(paths) = cache.borrow_mut().as_mut() {
            paths.insert(key, result.clone());
        }
    });
    result
}

fn normalize_uncached(path: &Path, resolve: bool) -> Result<PathBuf, EditError> {
    // Refused before any read, with the cause the glob matcher would give, so
    // the host's path limit cannot change the verdict or its reason (TSK-1258).
    if path.as_os_str().len() > MAX_GLOB_PATH_BYTES {
        return Err(EditError(format!(
            "cannot check the edit path against the protected paths: {PATH_PAST_BOUND}"
        )));
    }
    let path = crate::portable_path::without_verbatim(
        crate::portable_path::guard_path(path).map_err(EditError)?,
    );
    let mut result = PathBuf::new();
    // The length of `result` at the first name proven to hold nothing. Nothing
    // can exist below it, so the names under it are kept without a read, until
    // a `..` climbs back out of it. One walk per name was quadratic (TSK-1258).
    let mut absent_at = None;
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => result.push(prefix.as_os_str()),
            Component::RootDir => result.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                result.pop();
                if absent_at.is_some_and(|length| result.as_os_str().len() < length) {
                    absent_at = None;
                }
            }
            Component::Normal(part) => {
                let name = crate::git::GitName::from_os_str(part);
                let spelling = if cfg!(windows) {
                    Some(crate::portable_path::filesystem_spelling(
                        name.rule_text().map_err(|_| {
                            EditError("cannot normalize a Windows path component as text".into())
                        })?,
                    ))
                } else {
                    None
                };
                let part = spelling.as_deref().map_or(part, std::ffi::OsStr::new);
                // A normal component can look like a drive prefix when read
                // alone (`quoted/C:/tail` on Windows). Pushing it directly
                // would discard the preceding path. Keep it relative, even
                // when the platform cannot create that filename.
                if matches!(
                    Path::new(part).components().next(),
                    Some(Component::Prefix(_))
                ) {
                    let mut relative = std::ffi::OsString::from(".");
                    relative.push(std::path::MAIN_SEPARATOR_STR);
                    relative.push(part);
                    result.push(relative);
                } else {
                    result.push(part);
                }
                if resolve && absent_at.is_none() {
                    let (resolved, absent) = resolved_component(result)?;
                    result = resolved;
                    if absent {
                        absent_at = Some(result.as_os_str().len());
                    }
                }
            }
        }
    }
    Ok(result)
}

/// Branch alternatives commonly share all but their last component. Resolve
/// those prefixes once in the same invocation snapshot as complete operands.
/// The flag says this read proved that nothing can exist at the path. A cached
/// path gives `false`, which costs the caller one more read at most.
fn resolved_component(mut path: PathBuf) -> Result<(PathBuf, bool), EditError> {
    let key = (path.clone(), true);
    if let Some(cached) = NORMALIZED.with(|cache| {
        cache
            .borrow()
            .as_ref()
            .and_then(|paths| paths.get(&key).cloned())
    }) {
        return cached.map(|path| (path, false));
    }
    let result = (|| {
        if crate::absence::cannot_exist(&path)
            .map_err(|e| EditError(format!("cannot inspect {}: {e}", path.display())))?
        {
            return Ok((path, true));
        }
        match std::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                crate::portable_path::canonicalize(&path)
                    .map(|path| (path, false))
                    .map_err(|e| EditError(format!("cannot resolve {}: {e}", path.display())))
            }
            Ok(metadata) => {
                normalize_case(&mut path, &metadata).map_err(EditError)?;
                Ok((path, false))
            }
            Err(e) => Err(EditError(format!("cannot inspect {}: {e}", path.display()))),
        }
    })();
    NORMALIZED.with(|cache| {
        if let Some(paths) = cache.borrow_mut().as_mut() {
            paths.insert(key, result.clone().map(|(path, _)| path));
        }
    });
    result
}

pub(crate) const AUTHORITY_PATH: &str = "remote-tracking policy metadata";

/// How a shell write names a user or system git configuration file, which
/// [`repository_authority_target`] also covers (TSK-242 review round 12: the
/// shell sentence named remote-tracking metadata for it).
pub(crate) const GIT_CONFIG_AUTHORITY: &str = "a user or system git configuration file";

fn global_git_config_paths(root: &Path) -> Vec<PathBuf> {
    // Every home a shell of this user may read, as the startup class
    // reads them: `HOME`, and `USERPROFILE` where it names another
    // directory (TSK-242 review round 14).
    let homes = crate::portable_path::user_homes();
    let mut paths = Vec::new();
    for home in &homes {
        paths.push(home.join(".gitconfig"));
    }
    match std::env::var_os("XDG_CONFIG_HOME") {
        Some(xdg) => paths.push(PathBuf::from(xdg).join("git/config")),
        None => paths.extend(homes.iter().map(|home| home.join(".config/git/config"))),
    }
    // /dev/null deliberately disables global config; writes cannot change its contents.
    for name in ["GIT_CONFIG_GLOBAL", "GIT_CONFIG_SYSTEM"] {
        if let Some(path) = std::env::var_os(name)
            .filter(|s| !s.is_empty() && s != std::ffi::OsStr::new("/dev/null"))
        {
            paths.push(root.join(path));
        }
    }
    paths
}

/// A glob fallback must not hide a configured authority file beneath its
/// enclosing directory, even when that file has an ordinary name.
pub(crate) fn holds_global_git_config(target: &Path, root: &Path) -> bool {
    let paths = global_git_config_paths(root);
    [false, true].into_iter().any(|resolve| {
        normalized(target, resolve).map_or(true, |target| {
            paths.iter().any(|path| {
                normalized(path, resolve).map_or(true, |path| path.starts_with(&target))
            })
        })
    })
}

// File edits cannot establish which config keys are safe. The Git command
// checker still permits ordinary `git config --global user.name ...` updates.
pub(crate) fn global_git_config_target(target: &Path, root: &Path) -> bool {
    let paths = global_git_config_paths(root);
    // git reads its system file under the prefix it was built with
    // (`/etc/gitconfig`, `/opt/homebrew/etc/gitconfig`, a source build's
    // `~/etc/gitconfig`), so a `gitconfig` in any `etc` directory counts
    // (TSK-242 review round eleven).
    let system_file = |path: &Path| {
        path.file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("gitconfig"))
            && path
                .parent()
                .and_then(Path::file_name)
                .is_some_and(|dir| dir.eq_ignore_ascii_case("etc"))
    };
    [false, true].into_iter().any(|resolve| {
        normalized(target, resolve).is_ok_and(|target| {
            system_file(&target)
                || paths
                    .iter()
                    .any(|path| normalized(path, resolve).is_ok_and(|path| path == target))
        })
    })
}

/// `path` is `prefix` or lies below it, each component compared without
/// regard to ASCII case. Git's administrative names are lower case, and on a
/// case-insensitive filesystem a spelling such as `.git/Refs/Remotes` that
/// does not exist yet, which [`normalize_case`] cannot correct, still
/// creates the protected directory.
fn under_ignoring_case(path: &Path, prefix: &Path) -> bool {
    let mut parts = path.components();
    prefix.components().all(|want| {
        parts.next().is_some_and(|got| {
            got.as_os_str()
                .as_encoded_bytes()
                .eq_ignore_ascii_case(want.as_os_str().as_encoded_bytes())
        })
    })
}

/// `path` lies under `dir` and a component below it holds a non-ASCII byte.
/// A filesystem such as APFS may fold it onto a protected git name
/// (`remoteſ` names the same entry as `remotes`), and a component that does
/// not exist yet cannot be checked against the disk, so the path is judged
/// protected, failing closed (TSK-381 SF-3).
fn non_ascii_below(path: &Path, dir: &Path) -> bool {
    under_ignoring_case(path, dir)
        && path
            .components()
            .skip(dir.components().count())
            .any(|part| !part.as_os_str().as_encoded_bytes().is_ascii())
}

/// `a` and `b` name one path, components compared as [`under_ignoring_case`]
/// compares them.
fn same_ignoring_case(a: &Path, b: &Path) -> bool {
    a.components().count() == b.components().count() && under_ignoring_case(a, b)
}

/// Authority metadata cannot be relaxed by a policy read from that metadata.
pub(crate) fn repository_authority_target(target: &Path, root: &Path, ancestors: bool) -> bool {
    let read = |root: &Path| {
        if global_git_config_target(target, root) {
            return true;
        }
        let Ok(repo) = git2::Repository::discover(root) else {
            return false;
        };
        let mut paths = vec![
            (PathBuf::from("refs/remotes"), true),
            (PathBuf::from("packed-refs"), false),
            (PathBuf::from("config"), false),
            (PathBuf::from("config.worktree"), false),
            // The coordination ledger (ADR-0086): CodeFlow writes it from
            // inside its own process; an agent's direct edit is refused.
            (PathBuf::from("codeflow/coord"), true),
        ];
        if let Ok(names) = repo.worktrees() {
            // OS text rule (issue 79, `docs/architecture.md`): the names are kept
            // as bytes. A worktree whose folder name is not valid UTF-8 still has
            // a `config.worktree` that authority rests on, so it must stay in the
            // protected list instead of dropping out of it.
            for name in crate::git::name::names_of(&names) {
                // A folder the platform cannot hold as a path cannot be listed, so
                // the target is judged protected rather than left out.
                let Ok(folder) = name.os_path() else {
                    return true;
                };
                paths.push((
                    Path::new("worktrees").join(folder).join("config.worktree"),
                    false,
                ));
            }
        }
        for resolve in [false, true] {
            let (Ok(target), Ok(common)) = (
                normalized(target, resolve),
                normalized(repo.commondir(), resolve),
            ) else {
                continue;
            };
            if !under_ignoring_case(&target, &common) {
                continue;
            }
            if non_ascii_below(&target, &common) {
                return true;
            }
            for (name, directory) in &paths {
                let Ok(protected) = normalized(&common.join(name), resolve) else {
                    continue;
                };
                if same_ignoring_case(&target, &protected)
                    || (*directory && under_ignoring_case(&target, &protected))
                    || (ancestors && under_ignoring_case(&protected, &target))
                {
                    return true;
                }
            }
        }
        false
    };
    if read(root) {
        return true;
    }
    super::repo::target_roots(target, root).is_ok_and(|roots| roots.iter().any(|owner| read(owner)))
}

/// Inventory includes outside the guard's fixed protected-path class.
/// Doctor reports these potentially writable files and failed reads; ordinary
/// path checks do not launch a configuration probe per operand.
pub(crate) fn included_git_config_files(
    root: &Path,
) -> Result<Vec<crate::security::git_config::Include>, String> {
    crate::security::git_config::read(root, &[], &crate::security::git_config::Environment::new())
        .map(|config| config.includes)
}

/// Every checkout sharing this repository: its own working tree, the main
/// working tree and each registered linked worktree.
pub(crate) fn checkout_roots(repo: &git2::Repository) -> Result<Vec<PathBuf>, String> {
    let mut roots = Vec::new();
    if let Some(workdir) = repo.workdir() {
        roots.push(workdir.to_path_buf());
    }
    let main = git2::Repository::open(repo.commondir()).map_err(|e| {
        format!(
            "cannot open main checkout {}: {e}",
            repo.commondir().display()
        )
    })?;
    if let Some(workdir) = main.workdir() {
        roots.push(workdir.to_path_buf());
    }
    roots.extend(
        super::repo::registrations(repo)?
            .into_iter()
            .map(|admin| super::repo::checked_registration(&admin))
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .flatten(),
    );
    Ok(roots)
}

#[cfg(test)]
thread_local! {
    static PROTECTED_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The enforcement paths of every checkout sharing this repository, each
/// with whether it protects a whole directory and the base its ancestors
/// must lie in: the first component under its own checkout (`.claude`,
/// `.codeflow`), or the common git directory. A checkout nested in another
/// checkout's `.claude` (`.claude/worktrees/<name>`) is therefore not an
/// ancestor of its own files by lying inside the outer `.claude`.
fn protected_paths(repo: &git2::Repository) -> Result<Vec<(PathBuf, bool, PathBuf)>, String> {
    #[cfg(test)]
    PROTECTED_BUILDS.with(|count| count.set(count.get() + 1));
    // Reuse the action table's repository paths for every checkout; home
    // paths remain scoped to the caller's home in enforcement_patterns.
    let patterns: Vec<_> = actions::table()
        .claude_edit_denies
        .iter()
        .filter_map(|rule| {
            rule.strip_prefix("Edit(/")
                .and_then(|s| s.strip_suffix(')'))
        })
        .map(|relative| {
            relative
                .strip_suffix("/**")
                .map_or((relative, false), |prefix| (prefix, true))
        })
        .collect();
    let mut protected = Vec::new();
    // Protect the whole administrative namespace, including names Git does
    // not list yet. Otherwise three individually allowed creates can plant
    // a registration that locks every checkout on the next invocation.
    protected.push((
        repo.commondir().join("worktrees"),
        true,
        repo.commondir().to_path_buf(),
    ));
    // The namespace itself contains submodule enforcement state. Individual
    // descendants keep the Git-directory owner's precise protection set.
    protected.push((
        repo.commondir().join("modules"),
        false,
        repo.commondir().to_path_buf(),
    ));
    for admin in super::repo::registrations(repo)? {
        let registration = registration_at(&admin)?;
        // A registration withdrawn after the listing names no checkout path;
        // its administrative directory stays protected with `worktrees`.
        if let (None, Some(marker)) = (&registration.checkout, registration.marker) {
            let root = marker
                .parent()
                .ok_or("registration has no checkout parent")?
                .to_path_buf();
            protected.push((root.clone(), true, root));
        }
    }
    for root in checkout_roots(repo)? {
        // A linked checkout's pointer is an enforcement file in its own
        // right. Resolve this path like every other protected path, so an
        // alias outside the repository cannot hide the checkout spelling.
        // Its ancestor base is itself: an ordinary checkout root is not
        // an enforcement directory merely because it contains this file.
        let marker = root.join(".git");
        protected.push((marker.clone(), false, marker));
        for (relative, directory) in &patterns {
            // A linked checkout's .git is a pointer file. Git-owned paths
            // below it live in the shared administrative directory instead.
            if relative.starts_with(".git/") {
                continue;
            }
            let base = Path::new(relative)
                .components()
                .next()
                .map_or_else(|| root.clone(), |base| root.join(base));
            protected.push((root.join(relative), *directory, base));
        }
    }
    for (relative, directory) in &patterns {
        if let Some(name) = relative.strip_prefix(".git/") {
            protected.push((
                repo.commondir().join(name),
                *directory,
                repo.commondir().to_path_buf(),
            ));
        }
    }
    for (name, directory) in [
        ("HEAD", false),
        ("hooks", true),
        ("refs/remotes", true),
        // A direct write of a loose branch ref moves it without a ref
        // transaction, so no hook sees it (TSK-381 review).
        ("refs/heads", true),
        ("packed-refs", false),
        ("config", false),
        ("config.worktree", false),
        // An alternate object store adds objects Git reads as its own, so a
        // written list can make any content reachable (TSK-1002 Fable 13).
        ("objects/info/alternates", false),
        ("objects/info/http-alternates", false),
    ] {
        protected.push((
            repo.commondir().join(name),
            directory,
            repo.commondir().to_path_buf(),
        ));
    }
    Ok(protected)
}

/// One enforcement path, resolved both ways [`normalized`] reads paths
/// (lexically, and through symbolic links): the path, whether it protects
/// a whole directory, and the base its ancestors must lie in, resolved
/// when first needed. `None` where that reading fails.
struct ProtectedPath {
    path: [Result<PathBuf, String>; 2],
    directory: bool,
    /// Under the git administrative directory, so compared without ASCII
    /// case ([`under_ignoring_case`]).
    git_owned: bool,
    base: PathBuf,
    resolved_base: [std::cell::OnceCell<Result<PathBuf, String>>; 2],
}

struct ProtectedIndex {
    exact: std::collections::HashSet<PathBuf>,
    dirs: std::collections::HashSet<PathBuf>,
    git_owned: Vec<usize>,
    ancestors: std::cell::OnceCell<Result<std::collections::HashSet<PathBuf>, String>>,
}

struct ProtectedSet {
    entries: Vec<ProtectedPath>,
    /// Per-reading lookup index (`0` = lexical, `1` = resolved), built lazily
    /// when every entry normalized cleanly. `None` falls back to the linear
    /// scan to preserve exact fail-closed error handling.
    index: [std::cell::OnceCell<Option<ProtectedIndex>>; 2],
}

impl ProtectedSet {
    fn new(entries: Vec<ProtectedPath>) -> Self {
        Self {
            entries,
            index: Default::default(),
        }
    }

    fn matches(
        &self,
        target: &Path,
        reading: usize,
        resolve: bool,
        ancestors: bool,
    ) -> Result<bool, String> {
        let index = self.index[reading].get_or_init(|| {
            let mut exact = std::collections::HashSet::with_capacity(self.entries.len());
            let mut dirs = std::collections::HashSet::new();
            let mut git_owned = Vec::new();
            for (idx, entry) in self.entries.iter().enumerate() {
                let Ok(path) = entry.path[reading].as_ref() else {
                    return None;
                };
                if entry.git_owned {
                    git_owned.push(idx);
                } else {
                    exact.insert(path.clone());
                    if entry.directory {
                        dirs.insert(path.clone());
                    }
                }
            }
            Some(ProtectedIndex {
                exact,
                dirs,
                git_owned,
                ancestors: std::cell::OnceCell::new(),
            })
        });
        let Some(index) = index else {
            return self.matches_linear(target, reading, resolve, ancestors);
        };
        if index.exact.contains(target) || target.ancestors().any(|a| index.dirs.contains(a)) {
            return Ok(true);
        }
        if ancestors {
            let anc = index
                .ancestors
                .get_or_init(|| {
                    let mut set = std::collections::HashSet::new();
                    for entry in &self.entries {
                        if entry.git_owned {
                            continue;
                        }
                        let path = entry.path[reading].as_ref().map_err(Clone::clone)?;
                        let base = entry.resolved_base[reading]
                            .get_or_init(|| {
                                normalized(&entry.base, resolve).map_err(|error| error.to_string())
                            })
                            .as_ref()
                            .map_err(Clone::clone)?;
                        for ancestor in path.ancestors().take_while(|a| a.starts_with(base)) {
                            set.insert(ancestor.to_path_buf());
                        }
                    }
                    Ok(set)
                })
                .as_ref()
                .map_err(Clone::clone)?;
            if anc.contains(target) {
                return Ok(true);
            }
        }
        for &idx in &index.git_owned {
            let entry = &self.entries[idx];
            let path = entry.path[reading].as_ref().map_err(Clone::clone)?;
            let base = entry.resolved_base[reading]
                .get_or_init(|| normalized(&entry.base, resolve).map_err(|error| error.to_string()))
                .as_ref()
                .map_err(Clone::clone)?;
            if non_ascii_below(target, base)
                || same_ignoring_case(target, path)
                || (entry.directory && under_ignoring_case(target, path))
                || (ancestors
                    && under_ignoring_case(path, target)
                    && under_ignoring_case(target, base))
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn matches_linear(
        &self,
        target: &Path,
        reading: usize,
        resolve: bool,
        ancestors: bool,
    ) -> Result<bool, String> {
        for entry in &self.entries {
            let path = entry.path[reading].as_ref().map_err(Clone::clone)?;
            let under = |inner: &Path, outer: &Path| {
                if entry.git_owned {
                    under_ignoring_case(inner, outer)
                } else {
                    inner.starts_with(outer)
                }
            };
            let same = if entry.git_owned {
                same_ignoring_case(target, path)
            } else {
                target == *path
            };
            let base = || {
                entry.resolved_base[reading]
                    .get_or_init(|| {
                        normalized(&entry.base, resolve).map_err(|error| error.to_string())
                    })
                    .as_ref()
                    .map_err(Clone::clone)
            };
            if entry.git_owned && non_ascii_below(target, base()?) {
                return Ok(true);
            }
            if same
                || (entry.directory && under(target, path))
                || (ancestors && under(path, target) && under(target, base()?))
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

type Protected = std::rc::Rc<ProtectedSet>;

type ProtectedCache = std::collections::HashMap<PathBuf, Result<Option<Protected>, String>>;

struct CheckoutPaths {
    own: Option<[PathBuf; 2]>,
    roots: Vec<(PathBuf, [PathBuf; 2])>,
}

type CheckoutCache =
    std::collections::HashMap<PathBuf, Result<Option<std::rc::Rc<CheckoutPaths>>, String>>;

type RegistrationCache = std::collections::HashMap<
    PathBuf,
    std::collections::HashMap<PathBuf, Result<super::repo::CheckedRegistration, String>>,
>;

/// Registration facts share the common directory across main and linked
/// checkout readers. Errors are memoized too; no reader can bypass a conflict.
pub(super) fn registration_at(admin: &Path) -> Result<super::repo::CheckedRegistration, String> {
    let admin = normalized(admin, false).map_err(|error| error.to_string())?;
    let common = admin
        .parent()
        .and_then(Path::parent)
        .ok_or("worktree registration has no common directory")?
        .to_path_buf();
    REGISTRATIONS.with(|cache| match cache.borrow_mut().as_mut() {
        Some(map) => map
            .entry(common)
            .or_default()
            .entry(admin.clone())
            .or_insert_with(|| super::repo::read_registration(&admin))
            .clone(),
        None => super::repo::read_registration(&admin),
    })
}

type NormalizedCache = std::collections::HashMap<(PathBuf, bool), Result<PathBuf, EditError>>;

thread_local! {
    static NORMALIZED: std::cell::RefCell<Option<NormalizedCache>> =
        const { std::cell::RefCell::new(None) };
    static REGISTRATIONS: std::cell::RefCell<Option<RegistrationCache>> =
        const { std::cell::RefCell::new(None) };
    static PROTECTED: std::cell::RefCell<Option<ProtectedCache>> =
        const { std::cell::RefCell::new(None) };
    static CHECKOUTS: std::cell::RefCell<Option<CheckoutCache>> =
        const { std::cell::RefCell::new(None) };
}

/// While alive, each repository's enforcement paths are read and resolved
/// once on this thread. Normalized operands share that snapshot too, including
/// errors; dropping the outer scope discards it before the next command.
/// One guard evaluation judges many words against the
/// same repository, which the command being judged has not changed yet
/// (TSK-216 round 16).
pub struct RepoFactsScope {
    outer: bool,
}

impl RepoFactsScope {
    /// Start an invocation snapshot, retaining an outer scope when nested.
    #[must_use]
    pub fn enter() -> Self {
        let outer = PROTECTED.with(|cache| {
            let mut cache = cache.borrow_mut();
            let outer = cache.is_none();
            if outer {
                *cache = Some(std::collections::HashMap::new());
            }
            outer
        });
        if outer {
            NORMALIZED.with(|cache| *cache.borrow_mut() = Some(std::collections::HashMap::new()));
            super::repo::TARGET_ROOTS
                .with(|cache| *cache.borrow_mut() = Some(std::collections::HashMap::new()));
            super::repo::OWNERS
                .with(|cache| *cache.borrow_mut() = Some(std::collections::HashMap::new()));
            super::repo::LISTINGS
                .with(|cache| *cache.borrow_mut() = Some(std::collections::HashMap::new()));
            super::repo::SIBLING_GATE
                .with(|gate| *gate.borrow_mut() = Some(super::repo::SiblingGate::default()));
            #[cfg(target_os = "macos")]
            DIRECTORY_ENTRIES
                .with(|cache| *cache.borrow_mut() = Some(std::collections::HashMap::new()));
            super::git_guard::LINE_READS
                .with(|cache| *cache.borrow_mut() = Some(super::git_guard::LineReads::default()));
            REGISTRATIONS
                .with(|cache| *cache.borrow_mut() = Some(std::collections::HashMap::new()));
            CHECKOUTS.with(|cache| *cache.borrow_mut() = Some(std::collections::HashMap::new()));
        }
        Self { outer }
    }
}

impl Drop for RepoFactsScope {
    fn drop(&mut self) {
        if self.outer {
            NORMALIZED.with(|cache| *cache.borrow_mut() = None);
            super::repo::TARGET_ROOTS.with(|cache| *cache.borrow_mut() = None);
            super::repo::OWNERS.with(|cache| *cache.borrow_mut() = None);
            super::repo::LISTINGS.with(|cache| *cache.borrow_mut() = None);
            super::repo::SIBLING_GATE.with(|gate| *gate.borrow_mut() = None);
            #[cfg(target_os = "macos")]
            DIRECTORY_ENTRIES.with(|cache| *cache.borrow_mut() = None);
            super::git_guard::LINE_READS.with(|cache| *cache.borrow_mut() = None);
            REGISTRATIONS.with(|cache| *cache.borrow_mut() = None);
            PROTECTED.with(|cache| *cache.borrow_mut() = None);
            CHECKOUTS.with(|cache| *cache.borrow_mut() = None);
        }
    }
}

fn checkout_paths_at(root: &Path) -> Result<Option<std::rc::Rc<CheckoutPaths>>, String> {
    let read = || {
        let Some(repo) = super::repo::open(root)? else {
            return Ok(None);
        };
        let both = |path: &Path| -> Result<[PathBuf; 2], String> {
            Ok([
                normalized(path, false).map_err(|error| error.to_string())?,
                normalized(path, true).map_err(|error| error.to_string())?,
            ])
        };
        let own = repo.workdir().map(both).transpose()?;
        let roots = checkout_roots(&repo)?
            .into_iter()
            .map(|root| both(&root).map(|paths| (root, paths)))
            .collect::<Result<_, _>>()?;
        Ok(Some(std::rc::Rc::new(CheckoutPaths { own, roots })))
    };
    CHECKOUTS.with(|cache| match cache.borrow_mut().as_mut() {
        Some(map) => map.entry(root.to_path_buf()).or_insert_with(read).clone(),
        None => read(),
    })
}

/// An argv operand can name its current checkout as a project location.
/// Exact dot and dot-slash code literals also name a project location.
/// A code string can name the filesystem root as a fragment, such as
/// "/." in a runtime concatenation. Other ancestors still reach registered
/// checkouts. Neither exemption applies to enforcement files.
pub(crate) fn is_own_checkout_location(
    target: &Path,
    root: &Path,
    code_literal: Option<&str>,
) -> Result<bool, String> {
    let Some(checkouts) = checkout_paths_at(root)? else {
        return Ok(false);
    };
    let Some(own) = &checkouts.own else {
        return Ok(false);
    };
    let target = normalized(target, true).map_err(|error| error.to_string())?;
    Ok(
        ((code_literal.is_none() || matches!(code_literal, Some("." | "./"))) && target == own[1])
            || (code_literal.is_some() && target.has_root() && target.parent().is_none()),
    )
}

/// The enforcement paths of the repository at `root` ([`protected_paths`]),
/// resolved once per [`RepoFactsScope`] and otherwise on each call. `None`
/// outside a repository.
fn protected_at(root: &Path) -> Result<Option<Protected>, String> {
    let cached = |key: &Path| {
        PROTECTED.with(|cache| {
            cache
                .borrow()
                .as_ref()
                .and_then(|map| map.get(key))
                .cloned()
        })
    };
    if let Some(value) = cached(root) {
        return value;
    }
    let read = || {
        let Some(repo) = super::repo::open(root)? else {
            return Ok(None);
        };
        // Main and linked roots protect the same complete set. Validate the
        // caller's own discovery above, then reuse that set by common directory.
        let common = repo.commondir().to_path_buf();
        if let Some(value) = cached(&common) {
            return value;
        }
        let both = |path: &Path| {
            [false, true]
                .map(|resolve| normalized(path, resolve).map_err(|error| error.to_string()))
        };
        let resolved = protected_paths(&repo)?
            .iter()
            .map(|(path, directory, base)| ProtectedPath {
                path: both(path),
                directory: *directory,
                git_owned: path.starts_with(repo.commondir()),
                base: base.clone(),
                resolved_base: Default::default(),
            })
            .collect();
        let value = Ok(Some(std::rc::Rc::new(ProtectedSet::new(resolved))));
        PROTECTED.with(|cache| {
            if let Some(map) = cache.borrow_mut().as_mut() {
                map.insert(common, value.clone());
            }
        });
        value
    };
    let value = read();
    PROTECTED.with(|cache| {
        if let Some(map) = cache.borrow_mut().as_mut() {
            map.insert(root.to_path_buf(), value.clone());
        }
    });
    value
}

/// Resolve enforcement paths in every checkout sharing this repository.
/// Native edits protect files; shell writes also protect their ancestors.
pub(crate) fn repository_enforcement_target(
    target: &Path,
    root: &Path,
    ancestors: bool,
) -> Result<bool, String> {
    // An ancestor marker can change discovery for the entire session.
    for resolve in [false, true] {
        let target = normalized(target, resolve).map_err(|error| error.to_string())?;
        let session = normalized(root, resolve).map_err(|error| error.to_string())?;
        for ancestor in session.ancestors() {
            let marker = ancestor.join(".git");
            if target == marker
                || (target.starts_with(&marker)
                    && crate::absence::cannot_exist(&marker).map_err(|error| error.to_string())?)
            {
                return Ok(true);
            }
        }
    }
    let read = |root: &Path| -> Result<bool, String> {
        let Some(protected) = protected_at(root)? else {
            return Ok(false);
        };
        for (reading, resolve) in [false, true].into_iter().enumerate() {
            let target = normalized(target, resolve).map_err(|error| error.to_string())?;
            if protected.matches(&target, reading, resolve, ancestors)? {
                return Ok(true);
            }
        }
        Ok(false)
    };

    for owner in super::repo::target_roots(target, root)? {
        let found = read(&owner)?;
        if found {
            return Ok(true);
        }
    }
    Ok(false)
}

/// How many entries a protected directory is walked for before the walk
/// gives up and stands for the whole directory.
const CANDIDATE_WALK_LIMIT: usize = 4096;

/// The paths a `find` starting at `start` may hand to its action that hold
/// enforcement state or a registered checkout, resolved through symlinks:
/// each enforcement path and registered checkout root under `start`, every
/// directory between `start` and them (`start` included), `start` itself
/// when it lies inside a protected path, and the files inside a protected
/// directory. A protected directory too large to walk is represented by
/// `<dir>/*`, which every check reads as inside it.
pub(crate) fn find_candidates(start: &Path, root: &Path) -> Result<Vec<PathBuf>, String> {
    let read = |root: &Path| -> Result<Vec<PathBuf>, String> {
        let Some(protected) = protected_at(root)? else {
            return Ok(Vec::new());
        };
        let start = normalized(start, true).map_err(|error| error.to_string())?;
        let mut out: Vec<PathBuf> = Vec::new();
        let mut push = |path: PathBuf| {
            if !out.contains(&path) {
                out.push(path);
            }
        };
        let mut held: Vec<(PathBuf, bool)> = protected
            .entries
            .iter()
            .map(|entry| entry.path[1].clone().map(|path| (path, entry.directory)))
            .collect::<Result<_, _>>()?;
        if let Some(hidden) = super::repo::hidden_checkout_under(&start, root)? {
            held.push((hidden, false));
        }
        if let Some(checkouts) = checkout_paths_at(root)? {
            held.extend(
                checkouts
                    .roots
                    .iter()
                    .map(|(_, paths)| (paths[1].clone(), false)),
            );
        }
        for (path, directory) in held {
            if start.starts_with(&path) && (directory || start == path) {
                push(start.clone());
                continue;
            }
            if !path.starts_with(&start) {
                continue;
            }
            for ancestor in path.ancestors() {
                push(ancestor.to_path_buf());
                if ancestor == start {
                    break;
                }
            }
            if directory {
                let mut stack = vec![path.clone()];
                let mut seen = 0;
                while let Some(dir) = stack.pop() {
                    if crate::absence::proven_absent(&dir).map_err(|error| {
                        format!("cannot read protected directory {}: {error}", dir.display())
                    })? {
                        continue;
                    }
                    let entries = match std::fs::read_dir(&dir) {
                        Ok(entries) => entries,
                        Err(error) => {
                            return Err(format!(
                                "cannot read protected directory {}: {error}",
                                dir.display()
                            ))
                        }
                    };
                    for entry in entries {
                        let entry = entry.map_err(|error| {
                            format!("cannot read protected directory entry: {error}")
                        })?;
                        seen += 1;
                        if seen > CANDIDATE_WALK_LIMIT {
                            push(path.join("*"));
                            stack.clear();
                            break;
                        }
                        let entry_path = entry.path();
                        if entry
                            .file_type()
                            .map_err(|error| format!("cannot read protected file type: {error}"))?
                            .is_dir()
                        {
                            stack.push(entry_path.clone());
                        }
                        push(entry_path);
                    }
                }
            }
        }
        Ok(out)
    };

    let mut found_all = Vec::new();
    for owner in super::repo::target_roots(start, root)? {
        let found = read(&owner)?;
        found_all.extend(found);
    }
    Ok(found_all)
}

pub(crate) enum Checkout {
    Registered(PathBuf),
    Hidden(PathBuf),
}

/// The registered checkout of the repository at `root` that a recursive
/// delete of `target` would remove: one equal to `target` or inside it,
/// the main working tree included. Read lexically and with symlinks
/// resolved, so `..` and a symlinked spelling name the same checkout.
pub(crate) fn registered_checkout_under(
    target: &Path,
    root: &Path,
    except: Option<&Path>,
) -> Result<Option<Checkout>, String> {
    let read = |root: &Path| -> Result<Option<Checkout>, String> {
        let Some(checkouts) = checkout_paths_at(root)? else {
            return Ok(None);
        };
        let except: Vec<PathBuf> = except
            .into_iter()
            .flat_map(|path| [normalized(path, false), normalized(path, true)])
            .collect::<Result<_, _>>()
            .map_err(|e| e.to_string())?;
        for (reading, resolve) in [false, true].into_iter().enumerate() {
            let target = normalized(target, resolve).map_err(|e| e.to_string())?;
            for (checkout, paths) in &checkouts.roots {
                let path = &paths[reading];
                if path.starts_with(&target) && !except.contains(path) {
                    return Ok(Some(Checkout::Registered(checkout.clone())));
                }
            }
        }
        Ok(None)
    };

    for owner in super::repo::target_roots(target, root)? {
        let found = read(&owner)?;
        if found.is_some() {
            return Ok(found);
        }
        if let Some(hidden) = super::repo::hidden_checkout_under(target, &owner)? {
            if except != Some(hidden.as_path()) {
                return Ok(Some(Checkout::Hidden(hidden)));
            }
        }
    }
    Ok(None)
}

/// Whether `target` holds an enforcement path of any checkout sharing the
/// repository at `root`, read lexically and with symlinks resolved. A
/// recursive change of `target` reaches that path whatever checkout base
/// it lies in, so a linked checkout's root holds its own files (TSK-216
/// round 3).
pub(crate) fn holds_enforcement_files(target: &Path, root: &Path) -> Result<bool, String> {
    let read = |root: &Path| -> Result<bool, String> {
        let Some(protected) = protected_at(root)? else {
            return Ok(false);
        };
        for (reading, resolve) in [false, true].into_iter().enumerate() {
            let target = normalized(target, resolve).map_err(|e| e.to_string())?;
            for entry in &protected.entries {
                if entry.path[reading]
                    .as_ref()
                    .map_err(Clone::clone)?
                    .starts_with(&target)
                {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    };

    for owner in super::repo::target_roots(target, root)? {
        let found = read(&owner)?;
        if found {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The working tree of the checkout holding `dir`, when it is one.
pub(crate) fn checkout_root_of(dir: &Path) -> Option<PathBuf> {
    super::repo::open(dir)
        .ok()??
        .workdir()
        .map(Path::to_path_buf)
}

/// Whether the checkout holding `dir` has another registered checkout
/// inside its working tree, as a main checkout with `.worktrees/<name>`
/// does. A command whose target cannot be resolved there may delete one.
pub(crate) fn holds_registered_worktrees(dir: &Path) -> Result<bool, String> {
    let Some(repo) = super::repo::open(dir)? else {
        return Ok(false);
    };
    let Some(workdir) = repo.workdir() else {
        return Ok(false);
    };
    registered_checkout_under(workdir, dir, Some(workdir)).map(|held| held.is_some())
}

#[cfg(test)]
mod tests {
    #[test]
    fn protected_paths_are_built_once_per_guard_invocation() {
        let dir = tempfile::tempdir().unwrap();
        git2::Repository::init(dir.path()).unwrap();
        for _ in 0..2 {
            let _scope = RepoFactsScope::enter();
            PROTECTED_BUILDS.with(|count| count.set(0));
            for name in ["build", "out"] {
                let target = dir.path().join(name);
                assert!(!repository_enforcement_target(&target, dir.path(), true).unwrap());
                assert!(!holds_enforcement_files(&target, dir.path()).unwrap());
                assert!(find_candidates(&target, dir.path()).unwrap().is_empty());
            }
            assert_eq!(PROTECTED_BUILDS.with(std::cell::Cell::get), 1);
        }
    }

    #[test]
    fn r17_repository_readers_distinguish_absence_from_broken_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert!(protected_at(root).unwrap().is_none());
        assert!(find_candidates(root, root).unwrap().is_empty());
        assert!(registered_checkout_under(root, root, None)
            .unwrap()
            .is_none());
        assert!(!holds_enforcement_files(root, root).unwrap());
        assert!(!holds_registered_worktrees(root).unwrap());
        git2::Repository::init(root).unwrap();
        std::fs::remove_file(root.join(".git/HEAD")).unwrap();
        assert!(protected_at(root).is_err());
        assert!(find_candidates(root, root).is_err());
        assert!(registered_checkout_under(root, root, None).is_err());
        assert!(holds_enforcement_files(root, root).is_err());
        assert!(holds_registered_worktrees(root).is_err());
    }

    #[test]
    fn r16_linked_git_pointer_preserves_ordinary_and_protected_targets() {
        let dir = tempfile::tempdir().unwrap();
        let repo = git2::Repository::init(dir.path()).unwrap();
        let linked = dir.path().join("linked");
        let admin = repo.path().join("worktrees/linked");
        std::fs::create_dir_all(&admin).unwrap();
        std::fs::create_dir_all(&linked).unwrap();
        std::fs::write(
            admin.join("gitdir"),
            format!("{}\n", linked.join(".git").display()),
        )
        .unwrap();
        std::fs::write(admin.join("commondir"), "../..\n").unwrap();
        std::fs::write(admin.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(
            linked.join(".git"),
            format!("gitdir: {}\n", admin.display()),
        )
        .unwrap();
        assert!(!repository_enforcement_target(&linked.join("out.txt"), dir.path(), true).unwrap());
        assert!(repository_enforcement_target(&repo.path().join("config"), &linked, true).unwrap());
    }

    #[test]
    fn r15_patch_paths_match_native_crlf_framing() {
        let paths =
            patch_paths("*** Begin Patch\n*** Add File: notes.md\r\n+body\n*** End Patch\n")
                .unwrap();
        assert_eq!(paths, [PathBuf::from("notes.md")]);
    }

    use super::*;
    use serde_json::json;

    fn synthetic(tool: &str, input: Value) -> EditRequest {
        let mut payload = json!({"tool_name": tool});
        payload["tool_input"] = input;
        parse_payload(&payload.to_string()).unwrap().unwrap()
    }

    struct Fixture {
        temp: tempfile::TempDir,
        root: PathBuf,
        home: PathBuf,
    }
    impl Fixture {
        fn new() -> Self {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().join("repo");
            let home = temp.path().join("home");
            std::fs::create_dir_all(&root).unwrap();
            std::fs::create_dir_all(&home).unwrap();
            Self { temp, root, home }
        }
        fn ctx(&self) -> EditContext<'_> {
            EditContext {
                cwd: &self.root,
                root: &self.root,
                home: &self.home,
                git_common_dir: None,
                level: PolicyLevel::Block,
            }
        }
        fn refused(&self, path: &str) -> bool {
            !evaluate(&synthetic("write", json!({"path": path})), &self.ctx())
                .unwrap()
                .is_empty()
        }
    }

    #[test]
    fn system_git_config_files_are_refused_under_any_prefix() {
        // TSK-242 review round eleven: git reads its system file under the
        // prefix it was built with, so a `gitconfig` in any `etc` directory
        // is refused with `/etc/gitconfig`. Nothing is written.
        let fixture = Fixture::new();
        let prefix = fixture.temp.path().join("homebrew/etc");
        std::fs::create_dir_all(&prefix).unwrap();
        for path in [
            "/etc/gitconfig".to_string(),
            "/opt/homebrew/etc/gitconfig".to_string(),
            "/usr/local/etc/gitconfig".to_string(),
            prefix.join("gitconfig").display().to_string(),
        ] {
            assert!(fixture.refused(&path), "{path}");
        }
        for path in ["etc/gitconfig.example", "docs/gitconfig", "notes.md"] {
            assert!(!fixture.refused(path), "{path}");
        }
    }

    /// TSK-1258: a path the glob matcher cannot judge inside its bound is
    /// refused with the bound named, not reported as an enforcement path and
    /// never allowed, and before any read of the target, so a host's path
    /// limit cannot stall it or change its cause. The short path shows that
    /// the count sees an inspection. Many short components keep each one a
    /// valid name.
    #[test]
    fn a_path_past_the_glob_bound_is_refused_with_its_cause() {
        const TARGET: &str = "overlength-target";
        let fixture = Fixture::new();
        let judge = |path: String| {
            crate::absence::reads_naming(TARGET, || {
                evaluate(&synthetic("write", json!({"path": path})), &fixture.ctx())
            })
        };
        let (short, inspected) = judge(format!("{TARGET}/a/a/"));
        assert!(short.is_ok_and(|violations| violations.is_empty()));
        assert!(inspected > 0, "the count sees the short target's reads");
        let (long, inspected) = judge(format!("{TARGET}/{}", "a/".repeat(20_000)));
        let error = long.expect_err("a path past the bound must be refused");
        assert!(
            error
                .to_string()
                .contains("longer than the glob matcher's bound"),
            "{error}"
        );
        assert_eq!(inspected, 0, "the long target is refused unread");
        assert!(!fixture.refused("notes.md"), "a normal path is unchanged");
    }

    /// TSK-1258: the reads one judgment spends do not grow with how deep a
    /// path runs below its first missing name. One read per ancestor for
    /// each name is quadratic, and it held a Windows test past 1200 seconds:
    /// Windows reads a path of about 32 KiB where Unix refuses it near 1 or 4 KiB,
    /// so this counts reads at a depth every host can reach.
    #[test]
    fn a_missing_path_costs_the_same_reads_at_any_depth() {
        let reads_at = |depth: usize| {
            let fixture = Fixture::new();
            let path = format!("notes/{}", "a/".repeat(depth));
            let before = crate::absence::reads();
            let violations = evaluate(&synthetic("write", json!({"path": path})), &fixture.ctx())
                .expect("an ordinary missing path is judged");
            assert!(violations.is_empty());
            crate::absence::reads() - before
        };
        let (shallow, deep) = (reads_at(100), reads_at(400));
        assert!(deep < shallow * 2, "{shallow} reads at 100, {deep} at 400");
    }

    /// TSK-1258: a path as deep as the glob bound admits is judged on every
    /// host, and a protected path keeps its refusal by rule at that depth. An
    /// inspection error fails this test instead of reading as a refusal. On
    /// Windows this path reaches the filesystem, so a walk that is not linear
    /// stalls this test, and a bound past the Windows limit fails it.
    #[test]
    fn a_path_at_the_glob_bound_is_judged() {
        let fixture = Fixture::new();
        let root = normalized(&fixture.root, true).unwrap();
        let space = crate::security::pattern::MAX_GLOB_PATH_BYTES
            - root.as_os_str().len()
            - "/notes/".len();
        let deep = "a/".repeat(space / 2);
        assert!(!fixture.refused(&format!("notes/{deep}")));
        let protected = format!(".git/hooks/{}", &deep[..deep.len() - 8]);
        let violations = evaluate(
            &synthetic("write", json!({"path": protected})),
            &fixture.ctx(),
        )
        .expect("a protected path inside the bound is judged");
        assert!(
            violations
                .iter()
                .any(|violation| violation.rule == "git.hook_integrity"),
            "{violations:?}"
        );
    }

    /// TSK-1258: a `..` that leaves a missing name returns to a path that
    /// exists, so the links beyond it are still followed.
    #[cfg(unix)]
    #[test]
    fn a_link_past_a_missing_name_is_still_resolved() {
        let fixture = Fixture::new();
        let root = normalized(&fixture.root, true).unwrap();
        let real = root.join("real");
        std::fs::create_dir(&real).unwrap();
        std::os::unix::fs::symlink(&real, root.join("alias")).unwrap();
        assert_eq!(
            normalized(&root.join("missing/deeper/../../alias/file"), true).unwrap(),
            real.join("file")
        );
        assert_eq!(
            normalized(&root.join("missing/deeper/../alias/file"), true).unwrap(),
            root.join("missing/alias/file")
        );
    }

    /// TSK-1258 AC-3, reach of the cache-full condition: a guard call is one
    /// process whose glob cache starts empty, and the only patterns it
    /// compiles are the policy's own (the secret-read rules and the edit
    /// enforcement patterns, with a Git common directory, the largest case).
    /// While their distinct count stays under the cache size no guard call
    /// can fill the cache, so the stall of AC-1 needs a longer-lived process.
    #[test]
    fn one_guard_call_compiles_fewer_globs_than_the_cache_holds() {
        let fixture = Fixture::new();
        let common = fixture.temp.path().join("common");
        std::fs::create_dir_all(&common).unwrap();
        let ctx = EditContext {
            git_common_dir: Some(&common),
            ..fixture.ctx()
        };
        let enforcement = enforcement_patterns(&ctx).unwrap();
        let reads: BTreeSet<&str> = actions::table()
            .claude_read_groups
            .iter()
            .filter(|group| group.carveouts.is_empty())
            .flat_map(|group| group.denies.iter())
            .filter_map(|rule| rule.strip_prefix("Read(")?.strip_suffix(')'))
            .collect();
        eprintln!(
            "glob working set of one guard call: {} read patterns, {} edit patterns, cache holds {}",
            reads.len(),
            enforcement.len(),
            crate::security::pattern::GLOB_CACHE_ENTRIES
        );
        assert!(
            reads.len() + enforcement.len() < crate::security::pattern::GLOB_CACHE_ENTRIES,
            "{} read and {} edit patterns no longer fit the glob cache",
            reads.len(),
            enforcement.len()
        );
    }

    #[test]
    fn f9_truncated_inputs_are_refused() {
        for field in ["toolInputTruncated", "tool_input_truncated"] {
            let mut payload = json!({"toolName":"write","toolInput":{"file_path":"notes.md"}});
            payload[field] = json!(true);
            assert!(parse_payload(&payload.to_string())
                .unwrap_err()
                .to_string()
                .contains(field));
            payload[field] = json!(false);
            assert!(parse_payload(&payload.to_string()).unwrap().is_some());
        }
    }

    #[test]
    fn f10_native_fixtures_keep_duplicate_aliases() {
        for data in [
            include_str!("../../tests/fixtures/edit-hooks/grok-write.json"),
            include_str!("../../tests/fixtures/edit-hooks/grok-search-replace.json"),
        ] {
            let mut payload: Value = serde_json::from_str(data).unwrap();
            assert_eq!(
                payload["_fixture"]["provenance"],
                "native capture, grok 1.0.44"
            );
            assert_eq!(payload["toolInput"], payload["tool_input"]);
            assert!(parse_payload(&payload.to_string()).unwrap().is_some());
            payload["tool_input"]["file_path"] = json!("different.md");
            assert!(parse_payload(&payload.to_string()).is_err());
        }
    }

    /// A startup file refuses under the startup rule; the interpreter check
    /// that asks whether a word is an enforcement path must not count it
    /// (it would add a `git.hook_integrity` finding to the startup one).
    #[test]
    fn startup_files_are_not_enforcement_paths() {
        let f = Fixture::new();
        for startup in ["~/.zshrc", ".envrc", "sub/.envrc", "/etc/profile"] {
            assert!(
                !enforcement_path(startup, &f.root, &f.root, Some(&f.home)).unwrap(),
                "{startup}"
            );
        }
        assert!(enforcement_path("~/.codex/config.toml", &f.root, &f.root, Some(&f.home)).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn f8_uninspectable_pattern_does_not_block_unrelated_targets() {
        let f = Fixture::new();
        // A symlink loop gives deterministic metadata failure, even under root.
        std::os::unix::fs::symlink(".claude", f.home.join(".claude")).unwrap();
        assert!(!f.refused("notes.md"));
        assert!(!enforcement_path("src/lib.rs", &f.root, &f.root, Some(&f.home)).unwrap());
        assert!(evaluate(
            &synthetic(
                "write",
                json!({"path":f.home.join(".claude/settings.json")})
            ),
            &f.ctx()
        )
        .is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn f7_case_aliases_preserve_the_protected_suffix() {
        let f = Fixture::new();
        std::fs::create_dir(f.root.join(".codeflow")).unwrap();
        std::fs::write(f.root.join(".codeflow/policy.json"), "{}").unwrap();
        // The fixture must actually exercise a case-insensitive volume.
        assert!(f.root.join(".CODEFLOW/POLICY.JSON").exists());
        for path in [".CODEFLOW/policy.json", ".CODEFLOW/POLICY.JSON"] {
            assert!(f.refused(path), "{path}");
            assert!(enforcement_path(path, &f.root, &f.root, Some(&f.home)).unwrap());
        }
        assert!(!f.refused(".CODEFLOW/notes.md"));
        assert!(!f.refused(".CODEFLOW/policy.json.example"));
        std::fs::create_dir(f.root.join(".codex")).unwrap();
        assert!(f.refused(".CODEX/new.json"));
    }

    #[test]
    fn documented_hook_fixtures_protect_paths_and_allow_ordinary_edits() {
        let fixture = Fixture::new();
        // The root goes into JSON strings: a Windows path's backslashes are
        // escaped there.
        let root = serde_json::to_string(fixture.root.to_str().unwrap()).unwrap();
        let root = root.trim_matches('"');
        for data in [
            include_str!("../../tests/fixtures/edit-hooks/codex-apply-patch.json"),
            include_str!("../../tests/fixtures/edit-hooks/grok-write.json"),
            include_str!("../../tests/fixtures/edit-hooks/grok-search-replace.json"),
        ] {
            let protected = data
                .replace("/fixture/project", root)
                .replace("hello.txt", ".codex/config.toml")
                .replace("notes.txt", ".codeflow/policy.json");
            let request = parse_payload(&protected).unwrap().unwrap();
            assert!(!evaluate(&request, &fixture.ctx()).unwrap().is_empty());
            let ordinary = protected
                .replace(".codeflow/policy.json", "notes.md")
                .replace(".codex/config.toml", "notes.md");
            let request = parse_payload(&ordinary).unwrap().unwrap();
            assert!(evaluate(&request, &fixture.ctx()).unwrap().is_empty());
        }
    }

    /// TSK-242 AC-1: a native edit of a shell startup file refuses under
    /// `security.shell_startup` through every edit payload, in each
    /// spelling, whatever the integrity level; an ordinary file passes.
    #[test]
    fn startup_files_refuse_through_every_edit_payload() {
        let f = Fixture::new();
        let home = f.home.to_str().unwrap().to_string();
        let startup = |request: &EditRequest, ctx: &EditContext<'_>| {
            evaluate(request, ctx)
                .unwrap()
                .iter()
                .any(|v| v.rule == "security.shell_startup" && v.level_fixed)
        };
        let spellings = [
            "~/.zshrc".to_string(),
            format!("{home}/.bashrc"),
            format!("{home}/.ZSHENV"),
            format!("{home}/.config/fish/conf.d/x.fish"),
            format!("{home}/Documents/PowerShell/Microsoft.PowerShell_profile.ps1"),
            ".envrc".to_string(),
            "sub/.envrc".to_string(),
            "/etc/profile.d/x.sh".to_string(),
        ];
        for path in &spellings {
            let patch = format!("*** Begin Patch\n*** Add File: {path}\n+x\n*** End Patch\n");
            for request in [
                synthetic("Write", json!({"file_path": path})),
                synthetic(
                    "Edit",
                    json!({"file_path": path, "old_string": "a", "new_string": "b"}),
                ),
                synthetic("write", json!({"path": path})),
                synthetic("search_replace", json!({"path": path})),
                synthetic("apply_patch", json!(patch)),
            ] {
                assert!(startup(&request, &f.ctx()), "{path}");
                let off = EditContext {
                    level: PolicyLevel::Off,
                    ..f.ctx()
                };
                assert!(startup(&request, &off), "{path} with integrity off");
            }
        }
        // Relative from a home working directory, and through a link.
        let in_home = EditContext {
            cwd: &f.home,
            ..f.ctx()
        };
        assert!(startup(
            &synthetic("Write", json!({"file_path": ".zprofile"})),
            &in_home
        ));
        #[cfg(unix)]
        {
            std::fs::write(f.home.join(".zshrc"), "x").unwrap();
            std::os::unix::fs::symlink(f.home.join(".zshrc"), f.root.join("rc")).unwrap();
            assert!(startup(
                &synthetic("Write", json!({"file_path": "rc"})),
                &f.ctx()
            ));
        }
        for ordinary in ["notes.md", "src/zshrc.rs", "docs/profile.md"] {
            let request = synthetic("Write", json!({"file_path": ordinary}));
            assert!(
                evaluate(&request, &f.ctx()).unwrap().is_empty(),
                "{ordinary}"
            );
        }
    }

    /// Saved shell state at its known locations below the home refuses
    /// through every edit tool that names a file, all four Claude Code tools
    /// the shipped hook entries send here included, whatever the integrity
    /// level, for a file that does not exist yet too. A folder of
    /// the user's own named like a saved-state folder is not one.
    #[test]
    fn saved_state_edits_refuse_through_every_edit_tool() {
        let f = Fixture::new();
        std::fs::create_dir_all(f.home.join(".claude/session-env/abc")).unwrap();
        std::fs::create_dir_all(f.home.join(".config/herdr-core/templates")).unwrap();
        let refused = |request: &EditRequest, level: PolicyLevel| {
            let ctx = EditContext { level, ..f.ctx() };
            evaluate(request, &ctx)
                .unwrap()
                .iter()
                .any(|v| v.rule == "security.shell_startup" && v.level_fixed)
        };
        for target in [
            ".claude/session-env/abc/hook.sh",
            ".claude/session-env/new.sh",
            ".codex/shell_snapshots/s.sh",
            ".claude/shell-snapshots/snapshot-zsh-1.sh",
            ".config/herdr-core/templates/build.md",
        ] {
            let path = f.home.join(target).to_str().unwrap().to_string();
            let request_text =
                format!("*** Begin Patch\n*** Add File: {path}\n+x\n*** End Patch\n");
            for request in [
                synthetic("Write", json!({"file_path": path})),
                synthetic("Edit", json!({"file_path": path})),
                synthetic("MultiEdit", json!({"file_path": path, "edits": []})),
                synthetic("NotebookEdit", json!({"notebook_path": path})),
                synthetic("write", json!({"path": path})),
                synthetic("search_replace", json!({"path": path})),
                synthetic("apply_patch", json!(request_text)),
            ] {
                for level in [PolicyLevel::Block, PolicyLevel::Off] {
                    assert!(refused(&request, level), "{path}");
                }
            }
        }
        let own = f.root.join("notes");
        std::fs::create_dir_all(own.join("session-env")).unwrap();
        for path in [
            f.home.join(".claude/notes.md"),
            f.home.join(".config/herdr-core/config.toml"),
            own.join("session-env/x.sh"),
            own.join("shell_snapshots/s.sh"),
        ] {
            let path = path.to_str().unwrap().to_string();
            for request in [
                synthetic("MultiEdit", json!({"file_path": path, "edits": []})),
                synthetic("NotebookEdit", json!({"notebook_path": path})),
            ] {
                assert!(!refused(&request, PolicyLevel::Block), "{path}");
            }
        }
    }

    #[test]
    fn synthetic_snake_and_camel_payloads_extract_paths() {
        for (tool, input) in [
            ("Write", json!({"file_path":"src/lib.rs"})),
            ("Edit", json!({"filePath":"src/lib.rs"})),
            ("write", json!({"path":"src/lib.rs"})),
            ("search_replace", json!({"file_path":"src/lib.rs"})),
        ] {
            let snake = synthetic(tool, input.clone());
            let camel = parse_payload(
                &json!({"toolName":tool,"toolInput":input,"cwd":"/repo"}).to_string(),
            )
            .unwrap()
            .unwrap();
            assert_eq!(snake.paths, camel.paths);
            assert_eq!(camel.paths, vec![PathBuf::from("src/lib.rs")]);
        }
    }

    #[test]
    fn synthetic_patch_includes_add_delete_update_and_move_targets() {
        let patch = "*** Begin Patch\n*** Add File: a\n+x\n*** Delete File: b\n*** Update File: c\n*** Move to: d\n@@\n-x\n+y\n*** End Patch\n";
        for input in [json!(patch), json!({"patch":patch}), json!({"input":patch})] {
            assert_eq!(
                synthetic("apply_patch", input).paths,
                ["a", "b", "c", "d"].map(PathBuf::from)
            );
        }
        assert!(patch_paths("*** Begin Patch\n*** Move to: x\n*** End Patch").is_err());
        assert!(patch_paths("*** Begin Patch\n*** Add File: a\n+x").is_err());
    }

    #[test]
    fn every_table_enforcement_pattern_has_a_refused_witness() {
        let f = Fixture::new();
        for rule in &actions::table().claude_edit_denies {
            let pattern = rule
                .strip_prefix("Edit(")
                .unwrap()
                .strip_suffix(')')
                .unwrap();
            let path = if let Some(relative) = pattern.strip_prefix("~/") {
                f.home.join(relative.replace("**", "witness.json"))
            } else {
                f.root.join(
                    pattern
                        .strip_prefix('/')
                        .unwrap()
                        .replace("**", "witness.json"),
                )
            };
            assert!(f.refused(path.to_str().unwrap()), "{rule}");
        }
    }

    #[test]
    fn paired_paths_and_levels_use_the_existing_rule() {
        let f = Fixture::new();
        for path in [
            ".codeflow/policy.json",
            "./.codeflow//policy.json",
            "src/../.codeflow/policy.json",
            ".codex/new.json",
        ] {
            assert!(f.refused(path), "{path}");
        }
        for path in [
            "src/lib.rs",
            "README.md",
            ".env.example",
            ".codeflow/policy.json.example",
            ".codex-notes/config.toml",
            "assets/base/settings/default.json",
        ] {
            assert!(!f.refused(path), "{path}");
        }
        let request = synthetic("write", json!({"path":".codeflow/policy.json"}));
        for level in [PolicyLevel::Block, PolicyLevel::Warn] {
            let mut ctx = f.ctx();
            ctx.level = level;
            let findings = evaluate(&request, &ctx).unwrap();
            assert_eq!(findings.len(), 1);
            assert_eq!(findings[0].rule, "git.hook_integrity");
            assert_eq!(findings[0].level, level);
        }
        for level in [PolicyLevel::Allow, PolicyLevel::Off] {
            let mut ctx = f.ctx();
            ctx.level = level;
            assert!(evaluate(&request, &ctx).unwrap().is_empty());
        }
    }

    #[test]
    fn protected_patch_destination_and_source_both_refuse() {
        let f = Fixture::new();
        for (source, destination) in [
            ("src/a", ".codeflow/policy.json"),
            (".codeflow/policy.json", "src/a"),
        ] {
            let patch = format!("*** Begin Patch\n*** Add File: docs/new.md\n+ordinary\n*** Update File: {source}\n*** Move to: {destination}\n@@\n-x\n+y\n*** End Patch\n");
            let request = synthetic("apply_patch", json!(patch));
            assert_eq!(evaluate(&request, &f.ctx()).unwrap().len(), 1);
        }
        let content_only = "*** Begin Patch\n*** Add File: docs/example.md\n+*** Delete File: .codeflow/policy.json\n*** End Patch\n";
        assert!(
            evaluate(&synthetic("apply_patch", json!(content_only)), &f.ctx())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn shared_interpreter_entry_matches_paths_without_contents() {
        let f = Fixture::new();
        assert!(enforcement_path("~/.codex/config.toml", &f.root, &f.root, Some(&f.home)).unwrap());
        assert!(
            enforcement_path(".codeflow/policy.json", &f.root, &f.root, Some(&f.home)).unwrap()
        );
        assert!(!enforcement_path("README.md", &f.root, &f.root, Some(&f.home)).unwrap());
        assert!(enforcement_path("README.md", &f.root, &f.root, None).is_err());
    }

    #[test]
    fn aliases_must_agree_and_edit_targets_must_exist_in_payload() {
        for payload in [
            json!({"tool_name":"write","toolName":"Bash","tool_input":{"path":"x"}}),
            json!({"toolName":"write","toolInput":{"path":"x","file_path":".codex/config.toml"}}),
            json!({"toolName":"write","toolInput":{}}),
            json!({"tool_name":"apply_patch","tool_input":{"patch":"bad"}}),
        ] {
            assert!(parse_payload(&payload.to_string()).is_err());
        }
        assert!(parse_payload(r#"{"tool_name":"Read"}"#).unwrap().is_none());
    }

    #[test]
    fn cwd_relative_targets_and_git_common_dir_are_covered() {
        let f = Fixture::new();
        let subdir = f.root.join("src");
        std::fs::create_dir(&subdir).unwrap();
        let request = parse_payload(&json!({"toolName":"write","toolInput":{"path":"../.codeflow/policy.json"},"cwd":subdir}).to_string()).unwrap().unwrap();
        assert_eq!(evaluate(&request, &f.ctx()).unwrap().len(), 1);
        let common = f.temp.path().join("main/.git");
        // A gitfile must name real repository metadata; a dangling/empty
        // administration directory is deliberately refused by discovery.
        git2::Repository::init(f.temp.path().join("main"))
            .unwrap()
            .set_workdir(&f.root, true)
            .unwrap();
        std::fs::write(
            f.root.join(".git"),
            format!("gitdir: {}\n", common.display()),
        )
        .unwrap();
        let mut ctx = f.ctx();
        ctx.git_common_dir = Some(&common);
        assert!(
            evaluate(&synthetic("write", json!({"path":"src/lib.rs"})), &ctx)
                .unwrap()
                .is_empty()
        );
        let request = synthetic("write", json!({"path":common.join("config")}));
        assert_eq!(evaluate(&request, &ctx).unwrap().len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_ancestors_new_files_and_parent_traversal_are_covered() {
        use std::os::unix::fs::symlink;
        let f = Fixture::new();
        std::fs::create_dir_all(f.root.join(".codex/inside")).unwrap();
        symlink(f.root.join(".codex"), f.root.join("alias")).unwrap();
        assert!(f.refused("alias/new-file.json"));
        symlink(f.root.join(".codex/inside"), f.root.join("inner")).unwrap();
        assert!(f.refused("inner/../config.toml"));
        let ordinary = f.temp.path().join("ordinary");
        std::fs::create_dir(&ordinary).unwrap();
        symlink(&ordinary, f.root.join("ordinary-link")).unwrap();
        assert!(!f.refused("ordinary-link/new-file.rs"));
    }

    #[cfg(unix)]
    #[test]
    fn enforcement_file_symlink_protects_its_real_destination() {
        use std::os::unix::fs::symlink;
        let f = Fixture::new();
        std::fs::create_dir(f.root.join(".codeflow")).unwrap();
        let shared = f.temp.path().join("shared-policy.json");
        std::fs::write(&shared, "{}").unwrap();
        symlink(&shared, f.root.join(".codeflow/policy.json")).unwrap();
        assert!(f.refused(shared.to_str().unwrap()));
    }
    /// A repository whose linked worktree has the administrative folder name
    /// `caf\xe9`, which is not valid UTF-8, and the path of that folder. `None`
    /// when the file system refuses the name (APFS does), so the test runs where
    /// it can, as on Linux.
    #[cfg(unix)]
    fn repository_with_a_worktree_named_in_latin1() -> Option<(tempfile::TempDir, PathBuf)> {
        use std::os::unix::ffi::OsStrExt as _;
        let dir = tempfile::tempdir().unwrap();
        git2::Repository::init(dir.path()).unwrap();
        let admin = dir
            .path()
            .join(".git")
            .join("worktrees")
            .join(std::ffi::OsStr::from_bytes(b"caf\xe9"));
        std::fs::create_dir_all(&admin).ok()?;
        let checkout = dir.path().join("linked");
        std::fs::create_dir(&checkout).unwrap();
        std::fs::write(
            admin.join("gitdir"),
            format!("{}\n", checkout.join(".git").display()),
        )
        .unwrap();
        std::fs::write(admin.join("commondir"), "../..\n").unwrap();
        std::fs::write(admin.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        // A registered checkout needs the inverse pointer too. Keep the
        // administrative name's exact bytes rather than its display form.
        let mut marker = b"gitdir: ".to_vec();
        marker.extend_from_slice(admin.as_os_str().as_bytes());
        marker.push(b'\n');
        std::fs::write(checkout.join(".git"), marker).unwrap();
        Some((dir, admin))
    }

    /// TSK-422 AC-8: an agent's direct edit of the coordination ledger is
    /// refused under the reach rule, in the main checkout and through a
    /// linked worktree, while `CodeFlow`'s other state beside it is not.
    #[test]
    fn the_coordination_ledger_is_refused_to_a_direct_edit() {
        let dir = tempfile::tempdir().unwrap();
        let repo = git2::Repository::init(dir.path()).unwrap();
        let common = repo.commondir().to_path_buf();
        for file in [
            "events.jsonl",
            "counters.json",
            "coord.lock",
            "status/a.json",
        ] {
            let target = common.join("codeflow/coord").join(file);
            assert!(
                repository_authority_target(&target, dir.path(), false),
                "{file}"
            );
        }
        assert!(repository_authority_target(
            &common.join("codeflow"),
            dir.path(),
            true
        ));
        assert!(!repository_authority_target(
            &common.join("codeflow/registry-state.json"),
            dir.path(),
            false
        ));
    }

    /// Review finding on issue 79: a worktree whose folder name is not valid
    /// UTF-8 used to drop out of the protected list, leaving its
    /// `config.worktree` editable.
    #[cfg(unix)]
    #[test]
    fn a_worktree_named_in_latin1_keeps_its_config_protected() {
        let Some((dir, admin)) = repository_with_a_worktree_named_in_latin1() else {
            return;
        };
        let target = admin.join("config.worktree");
        assert!(repository_authority_target(&target, dir.path(), false));
        // TSK-381 SF-3: every path under a git-directory component with a
        // non-ASCII byte is refused, failing closed; an ordinary ASCII file
        // of the git directory stays outside the authority paths.
        assert!(repository_authority_target(
            &admin.join("other"),
            dir.path(),
            false
        ));
        assert!(!repository_authority_target(
            &dir.path().join(".git/description"),
            dir.path(),
            false
        ));
    }

    #[cfg(unix)]
    #[test]
    fn a_worktree_named_in_latin1_is_still_a_protected_checkout() {
        let Some((dir, _admin)) = repository_with_a_worktree_named_in_latin1() else {
            return;
        };
        let repo = git2::Repository::open(dir.path()).unwrap();
        let roots = checkout_roots(&repo).unwrap();
        assert!(
            roots.iter().any(|root| root.ends_with("linked")),
            "{roots:?}"
        );
    }

    /// Kept strict (issue 79): the rules that protect a path are text globs,
    /// so a path that is not valid UTF-8 is refused, not matched lossily.
    #[cfg(unix)]
    #[test]
    fn an_enforcement_path_that_is_not_utf8_is_refused() {
        use std::os::unix::ffi::OsStrExt as _;
        let path = Path::new(std::ffi::OsStr::from_bytes(b"/repo/caf\xe9.md"));
        let error = path_text(path).unwrap_err();
        assert!(error.0.contains("non-UTF-8"), "{}", error.0);
        assert!(path_text(Path::new("/repo/cafe.md")).is_ok());
    }
}

#[cfg(test)]
mod r22_tests {
    use super::*;
    #[test]
    fn r22_checkout_roots_refuses_unreadable_main() {
        let dir = tempfile::tempdir().unwrap();
        let repo = git2::Repository::init(dir.path()).unwrap();
        assert!(!checkout_roots(&repo).unwrap().is_empty());
        std::fs::remove_file(repo.path().join("HEAD")).unwrap();
        assert!(checkout_roots(&repo).is_err());
    }
    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn r22_normalize_case_refuses_unreadable_directory() {
        let dir = tempfile::tempdir().unwrap();
        let mut path = dir.path().join("Present");
        std::fs::write(&path, "").unwrap();
        let metadata = std::fs::metadata(&path).unwrap();
        assert!(!format!("{:?}", normalize_case(&mut path, &metadata)).starts_with("Err("));
        assert!(path.ends_with("Present"));
        std::fs::remove_file(&path).unwrap();
        std::fs::remove_dir(dir.path()).unwrap();
        assert!(format!("{:?}", normalize_case(&mut path, &metadata)).starts_with("Err("));
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn r22_normalize_case_keeps_unicode_case_alias_readable() {
        let dir = tempfile::tempdir().unwrap();
        let actual = dir.path().join("CAFÉ");
        std::fs::write(&actual, "").unwrap();
        let mut alias = dir.path().join("café");
        if let Ok(metadata) = std::fs::metadata(&alias) {
            normalize_case(&mut alias, &metadata).unwrap();
            assert_eq!(alias, actual);
        }
    }
    #[test]
    fn r22_normalized_missing_optional_path_is_allowed() {
        let dir = tempfile::tempdir().unwrap();
        assert!(normalized(&dir.path().join("missing/new.txt"), true).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn normalized_snapshot_ends_with_the_guard_invocation() {
        let temp = tempfile::tempdir().unwrap();
        let root = normalized(temp.path(), true).unwrap();
        let target = root.join("alias");
        let first = root.join("first");
        let second = root.join("second");
        std::fs::create_dir(&first).unwrap();
        std::fs::create_dir(&second).unwrap();
        std::os::unix::fs::symlink(&first, &target).unwrap();
        {
            let _outer = RepoFactsScope::enter();
            {
                let _nested = RepoFactsScope::enter();
                assert_eq!(normalized(&target, true).unwrap(), first);
            }
            std::fs::remove_file(&target).unwrap();
            std::os::unix::fs::symlink(&second, &target).unwrap();
            // Nested checks share one snapshot, even if the filesystem changes.
            assert_eq!(normalized(&target, true).unwrap(), first);
        }
        let _next = RepoFactsScope::enter();
        assert_eq!(normalized(&target, true).unwrap(), second);
    }

    /// TSK-1275: case recovery lists a settled directory once per guard
    /// evaluation, and a kept listing never answers differently from a fresh
    /// read: a rename moves the directory's stamp, a replaced entry is
    /// inspected live, and an identity that matches no entry is refused.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_kept_listing_answers_only_what_a_fresh_read_would() {
        use std::os::unix::fs::MetadataExt;
        let reads = || DIRECTORY_READS.with(std::cell::Cell::get);
        let lookup = |path: PathBuf, of: &Path| {
            let mut path = path;
            normalize_case(&mut path, &std::fs::symlink_metadata(of).unwrap()).map(|()| path)
        };
        let temp = tempfile::tempdir().unwrap();
        let root = normalized(temp.path(), true).unwrap();
        let (one, two) = (root.join("One"), root.join("Two"));
        std::fs::create_dir(&one).unwrap();
        std::fs::create_dir(&two).unwrap();
        {
            // A directory changed within the margin is listed but not kept.
            let _scope = RepoFactsScope::enter();
            let before = reads();
            assert_eq!(lookup(root.join("one"), &one).unwrap(), one);
            assert_eq!(lookup(root.join("two"), &two).unwrap(), two);
            assert_eq!(reads() - before, 2);
        }
        std::thread::sleep(std::time::Duration::from_secs(
            u64::try_from(KEPT_LISTING_MARGIN_SECS).unwrap() + 1,
        ));
        {
            // Settled: one listing answers both lookups in one evaluation.
            let _scope = RepoFactsScope::enter();
            let before = reads();
            assert_eq!(lookup(root.join("one"), &one).unwrap(), one);
            assert_eq!(lookup(root.join("TWO"), &two).unwrap(), two);
            assert_eq!(reads() - before, 1);
            // A rename moves the stamp, so the kept spelling is not returned.
            let renamed = root.join("ONE");
            std::fs::rename(&one, &renamed).unwrap();
            assert_eq!(lookup(root.join("one"), &renamed).unwrap(), renamed);
            // A replaced entry is answered from the live directory.
            std::fs::remove_dir(&two).unwrap();
            let new = root.join("tWo");
            std::fs::create_dir(&new).unwrap();
            assert_eq!(lookup(root.join("two"), &new).unwrap(), new);
            // An identity no entry carries is refused, as a fresh read would.
            let stray = tempfile::tempdir().unwrap();
            assert_ne!(
                std::fs::metadata(stray.path()).unwrap().ino(),
                std::fs::metadata(&new).unwrap().ino()
            );
            assert!(lookup(root.join("two"), stray.path()).is_err());
        }
        // Nothing crosses evaluations, and outside a scope nothing is kept.
        let before = reads();
        assert_eq!(
            lookup(root.join("one"), &root.join("ONE")).unwrap(),
            root.join("ONE")
        );
        assert_eq!(
            lookup(root.join("one"), &root.join("ONE")).unwrap(),
            root.join("ONE")
        );
        assert_eq!(reads() - before, 2);
        let _next = RepoFactsScope::enter();
        assert!(DIRECTORY_ENTRIES.with(|cache| cache.borrow().as_ref().unwrap().is_empty()));
    }

    #[test]
    fn normalized_interior_drive_text_keeps_its_parent() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::portable_path::canonicalize(dir.path()).unwrap();
        git2::Repository::init(&root).unwrap();
        for suffix in ["quoted/C:/tail", "quoted/c:/tail", "quoted/C:/../ordinary"] {
            let path = root.join(suffix);
            for resolve in [false, true] {
                let result = normalized(&path, resolve).unwrap();
                assert!(result.starts_with(&root), "{path:?}: {result:?}");
                assert!(super::repository_enforcement_target(&path, &root, false)
                    .is_ok_and(|protected| !protected));
            }
        }
    }
}
