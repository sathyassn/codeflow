//! The `sandbox` check (TSK-397, H-6): which text rule the exec guard
//! applies to shell calls in this project, and whether the state root is
//! writable from a sandboxed Claude Code session.
//!
//! The text rule is decided by the function the hook uses
//! ([`crate::hooks::sandbox_state::reasons`]), for a session started at the
//! project root, so the two cannot disagree. Strict is the default and
//! needs nothing. Relaxed is printed as the operator's choice, with the
//! ref it was read from; nothing here verifies a sandbox. The check fails
//! when the policy cannot be read (the hook then refuses every call) and
//! when a Claude Code grant it can read makes the state root
//! (`CODEFLOW_HOME`) writable from a sandboxed session. It does not claim
//! the state root is unwritable: Codex and Grok grants and what no file
//! shows are not computed.
//!
//! It also warns when a Claude Code settings layer, a Codex profile in
//! `.codex/config.toml` or a Grok profile in `.grok/sandbox.toml` grants
//! writes to the whole gate evidence folder (`gate-runs` under the state
//! root), which holds every repository's run records, and names the
//! repository's own subfolder as the grant to use instead (TSK-1635).
//! Grants are read lexically, in every harness through [`lexical`] and
//! [`split`]; an entry doctor cannot place is reported as unresolved, and a
//! file it cannot read or parse fails the check.

use std::path::{Path, PathBuf};
use std::time::Instant;

use super::{CheckResult, Options, Status};
use crate::hooks::sandbox_state::{self, Host};

pub(super) fn check(opts: &Options) -> CheckResult {
    let start = Instant::now();
    let root = Path::new(&opts.project_dir);
    let mut host = Host::for_session(root);
    if let Some(home) = &opts.harness_home {
        host.home = Some(home.clone());
        host.claude_config_dir = None;
    }
    let (status, message) = report(&host, opts.codeflow_home.as_deref(), &temporary_dirs());
    CheckResult {
        name: "sandbox".into(),
        status,
        message,
        duration: start.elapsed(),
    }
}

/// The temporary directories a sandboxed Claude Code session can write:
/// this process's, `/tmp` and, on macOS, the per-user folders. A session's
/// own may differ, so the list is broad.
fn temporary_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![std::env::temp_dir(), PathBuf::from("/tmp")];
    if cfg!(target_os = "macos") {
        dirs.push(PathBuf::from("/private/tmp"));
        dirs.push(PathBuf::from("/var/folders"));
        dirs.push(PathBuf::from("/private/var/folders"));
    }
    dirs
}

/// The check's status and lines for `host`, with the state root
/// `codeflow_home` and the temporary directories `temporary`.
pub(crate) fn report(
    host: &Host,
    codeflow_home: Option<&Path>,
    temporary: &[PathBuf],
) -> (Status, String) {
    let mut lines = Vec::new();
    let mut failed = false;
    match crate::hooks::landed_policy::load(&host.root) {
        Ok(authority) => {
            let policy: Vec<String> =
                sandbox_state::policy_reason(&authority, "the project policy")
                    .into_iter()
                    .collect();
            let reasons = sandbox_state::reasons(host, false, &policy);
            let integrity = authority.policy.git.hook_integrity;
            if reasons.is_empty() {
                lines.push(format!(
                    "text rule: relaxed by operator choice, not verified (`security.text_guard: relaxed` read from {}, the remote-tracking refs as last fetched; a process that can write the repository's `.git` can set those refs, and the OS sandbox is not checked)",
                    authority.source
                ));
                lines.push(format!(
                    "  the line's interpreter-argument findings take `git.hook_integrity: {integrity}`"
                ));
            } else {
                lines.push("text rule: strict".to_string());
                lines.extend(reasons.iter().map(|why| format!("  because {why}")));
                lines.push(format!(
                    "  the strict rule's own refusals always block; the line's interpreter-argument findings take `git.hook_integrity: {integrity}`"
                ));
            }
        }
        Err(error) => {
            failed = true;
            lines.push(format!(
                "policy: cannot be read ({error}); the exec guard refuses every shell call until it can, except one plain `git fetch` of a configured remote, and the literal worktree recovery commands when the repository itself cannot be read"
            ));
        }
    }
    lines.push(
        "  a recognized marked retry (`dangerouslyDisableSandbox`, verified on Claude Code 2.1.312) always takes the strict rule; a harness that sends no such field is judged by the rule above; a Claude Code call also needs `relaxed` in its session project's policy"
            .to_string(),
    );
    let mut wide = None;
    if let Some(home) = codeflow_home {
        match state_root(host, home, temporary) {
            Ok(None) => lines.push(format!(
                "state root: no Claude Code write grant read here reaches `{}` (the project, the temporary directory, and `allowWrite` and `additionalDirectories` in every settings layer); Codex and Grok grants are not checked",
                home.display()
            )),
            Ok(Some(why)) | Err(why) => {
                failed = true;
                lines.push(format!("state root: {why}"));
            }
        }
        let evidence = gate_evidence(host, home);
        lines.extend(evidence.lines);
        // A file that could not be read may hold a wide grant: fail closed.
        failed |= evidence.unsure;
        if !evidence.files.is_empty() {
            wide = Some(crate::remedy::DOCTOR_GATE_EVIDENCE_GRANT.with(&[
                ("path", &evidence.files.join(", ")),
                ("own", &format!("`{}`", evidence.own.display())),
            ]));
        }
    }
    lines.push("hooks configured: see `codeflow doctor --check hooks`".to_string());
    let status = if failed {
        Status::Fail
    } else if let Some(remedy) = wide {
        Status::Warn(remedy)
    } else {
        Status::Note(crate::remedy::DOCTOR_TEXT_RULE_UNSEEN.remedy())
    };
    (status, lines.join("\n"))
}

/// What [`gate_evidence`] found.
struct GateEvidence {
    /// The report lines.
    lines: Vec<String>,
    /// Each file, quoted, that holds a grant on the whole gate-runs folder.
    files: Vec<String>,
    /// The repository's own evidence folder.
    own: PathBuf,
    /// Whether a settings file could not be read or parsed, so a grant in
    /// it is unknown.
    unsure: bool,
}

/// How a write grant reaches the whole gate-runs folder.
#[derive(Clone, Copy)]
enum Reach {
    /// It names the folder or an ancestor of it.
    Whole,
    /// It holds a pattern that may cover the folder or every repository's
    /// subfolder, which doctor does not expand.
    Pattern,
    /// It names a folder doctor cannot place: `$HOME`, `${HOME}`, `~user`,
    /// a relative entry or a `~` entry with the home folder unknown.
    Unresolved,
}

impl Reach {
    /// The finding line for the grant `entry` in `place`, on `all`.
    fn line(self, entry: &str, place: &str, all: &Path) -> String {
        let all = all.display();
        match self {
            Self::Whole => {
                format!("  `{entry}` in {place} grants writes to the whole gate-runs folder `{all}`")
            }
            Self::Pattern => format!(
                "  `{entry}` in {place} may cover the whole gate-runs folder `{all}` or every repository's folder in it, through a pattern doctor does not expand"
            ),
            Self::Unresolved => format!(
                "  `{entry}` in {place} may cover the whole gate-runs folder `{all}` or every repository's folder in it, through a folder doctor does not resolve"
            ),
        }
    }
}

/// The gate-runs folder and the repository's own evidence folder in it,
/// both lexical.
struct Folders {
    all: PathBuf,
    own: PathBuf,
}

/// Findings: each line, with the quoted file that holds the grant.
type Found = Vec<(String, String)>;

/// The write grants a session's harness settings hold on the whole gate
/// evidence folder `<codeflow_home>/gate-runs` (TSK-1635). That folder holds
/// every repository's full-run records on the account, so a grant for gate
/// evidence names only the repository's own subfolder
/// ([`crate::testing::gate_guard::repository_evidence_dir`]). Read here:
/// every Claude Code settings layer's `allowWrite` and
/// `additionalDirectories`, every permissions profile in the project's
/// `.codex/config.toml` and every profile's `read_write` in its
/// `.grok/sandbox.toml`. A launch override and a user-level Codex or Grok
/// file are not read, and a grant on another repository's subfolder is not
/// judged.
fn gate_evidence(host: &Host, codeflow_home: &Path) -> GateEvidence {
    let folders = Folders {
        all: lexical(&codeflow_home.join(crate::testing::gate_guard::HOME_EVIDENCE_DIR)),
        own: lexical(&crate::testing::gate_guard::repository_evidence_dir(
            codeflow_home,
            &host.root,
        )),
    };
    let all = folders.all.display();
    let mut lines = vec![
        format!(
            "gate evidence: a write grant names only this repository's folder `{}`, never the gate-runs folder `{all}`, which holds every repository's run records",
            folders.own.display()
        ),
        "  grants are read lexically: no link is followed, and an entry doctor cannot place, such as `$HOME`, `${HOME}` or `~user`, is reported as unresolved".to_string(),
    ];
    let mut unsure = false;
    let mut found = claude_evidence_grants(host, &folders, &mut unsure);
    found.extend(codex_evidence_grants(
        host,
        &folders,
        &mut lines,
        &mut unsure,
    ));
    found.extend(grok_evidence_grants(
        host,
        &folders,
        &mut lines,
        &mut unsure,
    ));
    let mut files: Vec<String> = Vec::new();
    for (_, file) in &found {
        if !files.contains(file) {
            files.push(file.clone());
        }
    }
    if !found.is_empty() {
        lines.extend(found.into_iter().map(|(line, _)| line));
        lines.push(
            "  so a session can change every repository's run records on this account".to_string(),
        );
    } else if unsure {
        lines.push(format!(
            "  whether a write grant covers the whole gate-runs folder `{all}` cannot be established while a file named above cannot be read"
        ));
    } else {
        lines.push(format!(
            "  no write grant read here covers the whole gate-runs folder `{all}` (Claude Code settings layers, `.codex/config.toml` and `.grok/sandbox.toml` profiles; launch overrides and user-level Codex and Grok files are not read)"
        ));
    }
    GateEvidence {
        lines,
        files,
        own: folders.own,
        unsure,
    }
}

/// The Claude Code grants, from every settings layer, that reach the whole
/// gate-runs folder or that doctor cannot place. A layer that cannot be
/// read sets `unsure`; the state root line names it.
fn claude_evidence_grants(host: &Host, folders: &Folders, unsure: &mut bool) -> Found {
    let (grants, problems) = sandbox_state::claude_write_grants(host);
    *unsure |= !problems.is_empty();
    grants
        .into_iter()
        .filter_map(|(entry, file)| {
            let reach = match claude_grant_path(host, &entry) {
                Ok(path) => reach(&path, folders)?,
                Err(_) => Reach::Unresolved,
            };
            Some((reach.line(&entry, &file, &folders.all), file))
        })
        .collect()
}

/// The most bytes read from one Codex or Grok file, as from a Claude
/// settings layer.
const CONFIG_LIMIT: u64 = 16 * 1024 * 1024;

/// The text of the harness file `path`, `None` when nothing is there. A
/// link to a regular file is followed, as the harness follows it. Anything
/// else that is there and cannot be read as text is an error naming why: a
/// dangling link, a folder or other special file, a file over the limit or
/// one that is not UTF-8.
fn read_config(path: &Path) -> Result<Option<String>, String> {
    if crate::absence::metadata_optional(path)
        .map_err(|error| error.to_string())?
        .is_none()
    {
        return Ok(None);
    }
    let bytes = crate::bounded_file::read_bounded_following(path, CONFIG_LIMIT)
        .map_err(|error| error.to_string())?;
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| "not UTF-8".to_string())
}

/// The TOML table in the harness file `path`, `None` when it is absent.
/// A file that cannot be read or parsed is also `None`, after a line in
/// `lines` naming it as `what` and setting `unsure`.
fn config_table(
    path: &Path,
    what: &str,
    lines: &mut Vec<String>,
    unsure: &mut bool,
) -> Option<toml::Table> {
    let why = match read_config(path) {
        Ok(None) => return None,
        Ok(Some(text)) => match text.parse::<toml::Table>() {
            Ok(table) => return Some(table),
            Err(_) => "is not valid TOML".to_string(),
        },
        Err(error) => format!("cannot be read ({error})"),
    };
    *unsure = true;
    lines.push(format!(
        "  {what}: `{}` {why}, so its grants are unknown",
        path.display()
    ));
    None
}

/// The profiles in the project's `.codex/config.toml` that write the whole
/// gate-runs folder or may cover it, their `extends` chains merged and the
/// most specific entry deciding, as in the `permissions` check. A file that
/// cannot be read or parsed adds a line to `lines` and sets `unsure`.
fn codex_evidence_grants(
    host: &Host,
    folders: &Folders,
    lines: &mut Vec<String>,
    unsure: &mut bool,
) -> Found {
    let path = host.root.join(".codex/config.toml");
    let Some(config) = config_table(&path, "Codex profiles", lines, unsure) else {
        return Vec::new();
    };
    let Some(profiles) = config.get("permissions").and_then(toml::Value::as_table) else {
        return Vec::new();
    };
    let file = format!("`{}`", path.display());
    let home = host.home.as_deref();
    let all = folders.all.display();
    let mut found = Vec::new();
    for name in profiles.keys() {
        let entries = super::codex_profile_entries(profiles, name, home);
        let line = match super::codex_grant(&entries, &folders.all, Some(&folders.own), home) {
            super::CodexGrant::Write => format!(
                "  Codex profile `{name}` in {file} writes the whole gate-runs folder `{all}`"
            ),
            super::CodexGrant::Unresolved => format!(
                "  Codex profile `{name}` in {file} may cover the whole gate-runs folder `{all}` or every repository's folder in it, through an entry doctor does not resolve"
            ),
            super::CodexGrant::NotWrite => continue,
        };
        found.push((line, file.clone()));
    }
    found
}

/// The `read_write` entries of the profiles in the project's
/// `.grok/sandbox.toml` that reach the whole gate-runs folder. Grok expands
/// no `~`, so an entry that is not absolute is taken from the project; a
/// `$` or `~user` entry is unresolved. A file that cannot be read or parsed
/// adds a line to `lines` and sets `unsure`.
fn grok_evidence_grants(
    host: &Host,
    folders: &Folders,
    lines: &mut Vec<String>,
    unsure: &mut bool,
) -> Found {
    let path = host.root.join(".grok/sandbox.toml");
    let Some(config) = config_table(&path, "Grok profiles", lines, unsure) else {
        return Vec::new();
    };
    let file = format!("`{}`", path.display());
    let mut found = Vec::new();
    let profiles = config.get("profiles").and_then(toml::Value::as_table);
    for (name, profile) in profiles.into_iter().flatten() {
        let entries = profile
            .get("read_write")
            .and_then(toml::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(toml::Value::as_str);
        for entry in entries {
            let reach = match spelling(entry) {
                Spelling::Absolute => reach(Path::new(entry), folders),
                Spelling::Unexpanded => Some(Reach::Unresolved),
                Spelling::Home(_) | Spelling::Relative => reach(&host.root.join(entry), folders),
            };
            if let Some(reach) = reach {
                let place = format!("Grok profile `{name}` of {file}");
                found.push((reach.line(entry, &place, &folders.all), file.clone()));
            }
        }
    }
    found
}

/// Whether a write grant on `grant`, an absolute path that may hold a
/// pattern, reaches the whole gate-runs folder: it names that folder or an
/// ancestor of it, or holds a pattern whose literal folder is related to it
/// and is not inside the repository's own folder. A `..` after a pattern
/// can climb out of any folder, so it is never exempt.
fn reach(grant: &Path, folders: &Folders) -> Option<Reach> {
    let Folders { all, own } = folders;
    let Some(Split { dir, pattern }) = split(grant) else {
        return Some(Reach::Pattern);
    };
    if pattern {
        let related = all.starts_with(&dir) || dir.starts_with(all);
        return (related && !dir.starts_with(own)).then_some(Reach::Pattern);
    }
    all.starts_with(&dir).then_some(Reach::Whole)
}

/// How a write grant entry starts, read the same way for every harness:
/// `/` and `\` both separate, and a drive letter (`C:\` or `C:/`) starts an
/// absolute path on any host.
pub(super) enum Spelling<'a> {
    /// `~`, or `~/` or `~\` and the rest, under the home folder.
    Home(&'a str),
    /// An absolute path.
    Absolute,
    /// `$HOME`, `${HOME}`, another variable or `~user`, which doctor does
    /// not expand.
    Unexpanded,
    /// Relative to the harness's working folder.
    Relative,
}

/// How the write grant `entry` starts.
pub(super) fn spelling(entry: &str) -> Spelling<'_> {
    if entry == "~" {
        Spelling::Home("")
    } else if let Some(rest) = entry
        .strip_prefix("~/")
        .or_else(|| entry.strip_prefix("~\\"))
    {
        Spelling::Home(rest)
    } else if entry.starts_with(['~', '$']) {
        Spelling::Unexpanded
    } else if entry.starts_with(['/', '\\'])
        || matches!(entry.as_bytes(), [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic())
        || Path::new(entry).is_absolute()
    {
        Spelling::Absolute
    } else {
        Spelling::Relative
    }
}

/// Why a write grant names no path doctor can place.
pub(super) enum Unresolved {
    /// It starts with `~` and the home folder is unknown.
    NoHome,
    /// It is relative.
    Relative,
    /// It starts with a variable or `~user`.
    Unexpanded,
}

/// The absolute path a Claude Code write grant `entry` names.
fn claude_grant_path(host: &Host, entry: &str) -> Result<PathBuf, Unresolved> {
    grant_path(entry, host.home.as_deref())
}

/// The absolute path the write grant `entry` names, with `home` for a `~`
/// entry, before its `..` components and patterns are read: [`split`]
/// reads them. A Claude Code `//` entry is absolute from the root.
pub(super) fn grant_path(entry: &str, home: Option<&Path>) -> Result<PathBuf, Unresolved> {
    match spelling(entry) {
        Spelling::Home("") => home.map(Path::to_path_buf).ok_or(Unresolved::NoHome),
        Spelling::Home(rest) => {
            // `~//x` is still under the home folder, never `/x`.
            let rest = Path::new(rest);
            let rest = rest.strip_prefix("/").unwrap_or(rest);
            home.map(|home| home.join(rest)).ok_or(Unresolved::NoHome)
        }
        Spelling::Absolute => Ok(entry
            .strip_prefix("//")
            .map_or_else(|| PathBuf::from(entry), |rest| Path::new("/").join(rest))),
        Spelling::Unexpanded => Err(Unresolved::Unexpanded),
        Spelling::Relative => Err(Unresolved::Relative),
    }
}

/// A grant path read up to its first pattern component.
pub(super) struct Split {
    /// The folder before the first component holding `*`, `?`, `[` or
    /// `{`, or the whole path when none does, in [`lexical`] form.
    pub(super) dir: PathBuf,
    /// Whether a component holds a pattern.
    pub(super) pattern: bool,
}

/// `grant` read up to its first pattern component; `None` when a `..`
/// follows a pattern, since the folder it names then depends on what the
/// pattern matches.
pub(super) fn split(grant: &Path) -> Option<Split> {
    let mut dir = PathBuf::new();
    let mut pattern = false;
    for component in separated(grant).components() {
        if pattern {
            if component == std::path::Component::ParentDir {
                return None;
            }
            continue;
        }
        // Found in the name's bytes, never decoded (issue 79).
        let bytes = component.as_os_str().as_encoded_bytes();
        if bytes.iter().any(|byte| b"*?[{".contains(byte)) {
            pattern = true;
        } else {
            dir.push(component);
        }
    }
    Some(Split {
        dir: lexical(&dir),
        pattern,
    })
}

/// Why the state root (`CODEFLOW_HOME`) is writable from a sandboxed
/// Claude Code session: inside the project, under a temporary directory
/// the sandbox lets a session write, or at or under an `allowWrite` or
/// `additionalDirectories` entry of any layer. `Err` when a layer cannot be
/// read or an entry is relative, so its origin cannot be established.
fn state_root(host: &Host, home: &Path, temporary: &[PathBuf]) -> Result<Option<String>, String> {
    let home = lexical(home);
    if home.starts_with(lexical(&host.root)) {
        return Ok(Some(format!(
            "`{}` is inside the project, which a sandboxed session can write",
            home.display()
        )));
    }
    for dir in temporary {
        if home.starts_with(lexical(dir)) {
            return Ok(Some(format!(
                "`{}` is under the temporary directory `{}`, which a sandboxed session can write",
                home.display(),
                dir.display()
            )));
        }
    }
    let (grants, problems) = sandbox_state::claude_write_grants(host);
    if let Some(problem) = problems.first() {
        return Err(format!(
            "whether `{}` is writable cannot be established: {problem}",
            home.display()
        ));
    }
    for (entry, file) in grants {
        let path = match claude_grant_path(host, &entry) {
            Ok(path) => path,
            Err(Unresolved::NoHome) => {
                return Err(format!(
                    "whether `{}` is writable cannot be established: the home directory for `{entry}` in {file} is unknown",
                    home.display()
                ))
            }
            Err(Unresolved::Relative) => {
                return Err(format!(
                    "whether `{}` is writable cannot be established: the write grant `{entry}` in {file} is relative",
                    home.display()
                ))
            }
            Err(Unresolved::Unexpanded) => {
                return Err(format!(
                    "whether `{}` is writable cannot be established: the write grant `{entry}` in {file} starts with a variable or `~user`, which doctor does not expand",
                    home.display()
                ))
            }
        };
        if split(&path).is_none() {
            return Err(format!(
                "whether `{}` is writable cannot be established: the write grant `{entry}` in {file} has a `..` after a pattern",
                home.display()
            ));
        }
        if home.starts_with(lexical(&path)) {
            return Ok(Some(format!(
                "`{}` is under the sandbox write grant `{entry}` in {file}",
                home.display()
            )));
        }
    }
    Ok(None)
}

/// `path` resolved lexically, the one form in which every harness's grants
/// and the folders they are compared with are read: `\` separates as `/`
/// does on any host, `.` is dropped and `..` removes the component before
/// it, never above the root. No link is followed.
pub(super) fn lexical(path: &Path) -> PathBuf {
    crate::security::outward::lexical_join(Path::new("/"), &separated(path))
}

/// `path` with each `\` read as a separator, as Windows reads it; there it
/// already is one.
fn separated(path: &Path) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
        let bytes = path
            .as_os_str()
            .as_bytes()
            .iter()
            .map(|&byte| if byte == b'\\' { b'/' } else { byte })
            .collect();
        PathBuf::from(std::ffi::OsString::from_vec(bytes))
    }
    #[cfg(not(unix))]
    {
        path.to_path_buf()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A session started at `<dir>/project`, a repository with the shipped
    /// Claude preset committed and no remote.
    fn host(dir: &Path) -> Host {
        let root = dir.join("project");
        let path = root.join(".claude/settings.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, preset()).unwrap();
        git2::Repository::init(&root).unwrap();
        Host {
            session: Some(root.clone()),
            cwd: root.clone(),
            root,
            home: Some(dir.join("home")),
            claude_config_dir: None,
            managed_file: Some(dir.join("managed/managed-settings.json")),
            managed_dir: None,
            native_windows: false,
        }
    }

    fn preset() -> String {
        let mut settings: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../assets/base/settings/default.json"
        ))
        .unwrap();
        crate::security::actions::table().apply_to_claude_preset(&mut settings);
        settings.to_string()
    }

    /// AC-5: with no relaxed choice the line reads strict and names why,
    /// and the hook's function agrees; a relaxed working copy is not
    /// honoured.
    #[test]
    fn the_text_rule_is_strict_by_default() {
        let dir = tempfile::tempdir().unwrap();
        let host = host(dir.path());
        let (status, message) = report(&host, None, &[]);
        assert!(matches!(status, Status::Note(_)), "{status:?}: {message}");
        assert!(
            message.contains("text rule: strict")
                && message.contains("keeps the default `security.text_guard: strict`"),
            "{message}"
        );
        let policy = host.root.join(".codeflow/policy.json");
        std::fs::create_dir_all(policy.parent().unwrap()).unwrap();
        std::fs::write(&policy, r#"{"security":{"text_guard":"relaxed"}}"#).unwrap();
        let (_, message) = report(&host, None, &[]);
        assert!(
            message.contains("text rule: strict") && message.contains("not honoured"),
            "{message}"
        );
        assert!(!message.contains("relaxed by operator choice"), "{message}");
    }

    /// The `CodeFlow` home `<dir>/home/.codeflow` of `host`, its gate-runs
    /// folder and the repository's own evidence folder under it.
    fn evidence(host: &Host) -> (PathBuf, PathBuf, PathBuf) {
        let home = host.home.clone().unwrap().join(".codeflow");
        let own = crate::testing::gate_guard::repository_evidence_dir(&home, &host.root);
        (home.clone(), home.join("gate-runs"), own)
    }

    /// TSK-1635 AC-1: the shipped Claude presets, Codex profiles and Grok
    /// profiles grant no write on the whole gate-runs folder, and the grant
    /// doctor names for gate evidence is the repository's own subfolder.
    #[test]
    fn the_shipped_settings_grant_no_whole_evidence_folder() {
        let dir = tempfile::tempdir().unwrap();
        let host = host(dir.path());
        let (home, all, own) = evidence(&host);
        assert_eq!(own.parent(), Some(all.as_path()), "{}", own.display());
        let codex = host.root.join(".codex/config.toml");
        std::fs::create_dir_all(codex.parent().unwrap()).unwrap();
        std::fs::write(
            &codex,
            include_str!("../../../../assets/base/codex/config.toml"),
        )
        .unwrap();
        let grok = host.root.join(".grok/sandbox.toml");
        std::fs::create_dir_all(grok.parent().unwrap()).unwrap();
        std::fs::write(
            &grok,
            include_str!("../../../../assets/base/grok/sandbox.toml"),
        )
        .unwrap();
        for preset in [
            include_str!("../../../../assets/base/settings/default.json"),
            include_str!("../../../../assets/base/settings/acceptEdits.json"),
            include_str!("../../../../assets/base/settings/bypass-sandboxed.json"),
        ] {
            let mut settings: serde_json::Value = serde_json::from_str(preset).unwrap();
            crate::security::actions::table().apply_to_claude_preset(&mut settings);
            std::fs::write(
                host.root.join(".claude/settings.json"),
                settings.to_string(),
            )
            .unwrap();
            let (status, message) = report(&host, Some(&home), &[]);
            assert!(matches!(status, Status::Note(_)), "{status:?}: {message}");
            assert!(
                message.contains(&format!(
                    "gate evidence: a write grant names only this repository's folder `{}`",
                    own.display()
                )) && message.contains(&format!(
                    "no write grant read here covers the whole gate-runs folder `{}`",
                    all.display()
                )),
                "{message}"
            );
        }
    }

    /// TSK-1635 AC-2: a write grant on the whole gate-runs folder, in a
    /// Claude settings layer, a Codex profile or a Grok profile, is a
    /// finding that names its file and the repository's own folder; a grant
    /// on that folder alone is not.
    #[test]
    fn a_grant_on_the_whole_evidence_folder_is_a_finding() {
        let dir = tempfile::tempdir().unwrap();
        let host = host(dir.path());
        let (home, all, own) = evidence(&host);
        let user = host.home.clone().unwrap();
        let own_tilde = format!("~/{}", own.strip_prefix(&user).unwrap().display());
        let wide = |file: &Path, entry: &str, how: &str| {
            let (status, message) = report(&host, Some(&home), &[]);
            let Status::Warn(remedy) = &status else {
                panic!("{status:?}: {message}");
            };
            assert!(
                message.contains(&format!("`{entry}`"))
                    && message.contains(&format!("`{}`", file.display()))
                    && message.contains(&format!(
                        "{how} the whole gate-runs folder `{}`",
                        all.display()
                    )),
                "{message}"
            );
            assert!(
                remedy.contains(&format!("`{}`", file.display()))
                    && remedy.contains(&format!("`{}`", own.display())),
                "{remedy}"
            );
        };
        let narrow = || {
            let (status, message) = report(&host, Some(&home), &[]);
            assert!(matches!(status, Status::Note(_)), "{status:?}: {message}");
            assert!(
                message.contains("no write grant read here covers the whole gate-runs folder"),
                "{message}"
            );
        };
        // Claude Code: the folder, with a trailing slash and absolute. An
        // ancestor also reaches the state root, which fails first
        // (`an_ancestor_grant_fails_before_it_warns`).
        let local = host.root.join(".claude/settings.local.json");
        let claude = |entry: &str| {
            std::fs::write(
                &local,
                serde_json::json!({"sandbox":{"filesystem":{"allowWrite":[entry]}}}).to_string(),
            )
            .unwrap();
        };
        for entry in ["~/.codeflow/gate-runs", "~/.codeflow/gate-runs/"] {
            claude(entry);
            wide(&local, entry, "grants writes to");
        }
        let absolute = all.display().to_string();
        claude(&absolute);
        wide(&local, &absolute, "grants writes to");
        claude("~/.codeflow/gate-runs/*");
        wide(&local, "~/.codeflow/gate-runs/*", "may cover");
        for entry in [own.display().to_string(), own_tilde.clone()] {
            claude(&entry);
            narrow();
        }
        std::fs::remove_file(&local).unwrap();
        // Codex: a profile's filesystem entry, through its `extends` chain.
        let codex = host.root.join(".codex/config.toml");
        std::fs::create_dir_all(codex.parent().unwrap()).unwrap();
        std::fs::write(
            &codex,
            "[permissions.base.filesystem]\n\"~/.codeflow/gate-runs\" = \"write\"\n[permissions.seat]\nextends = \"base\"\n",
        )
        .unwrap();
        wide(&codex, "seat", "writes");
        std::fs::write(
            &codex,
            format!("[permissions.seat.filesystem]\n\"{own_tilde}\" = \"write\"\n"),
        )
        .unwrap();
        narrow();
        std::fs::remove_file(&codex).unwrap();
        // Grok: a profile's `read_write` entry, absolute or a glob.
        let grok = host.root.join(".grok/sandbox.toml");
        std::fs::create_dir_all(grok.parent().unwrap()).unwrap();
        std::fs::write(
            &grok,
            format!("[profiles.seat]\nread_write = [\"{absolute}\"]\n"),
        )
        .unwrap();
        wide(&grok, &absolute, "grants writes to");
        let glob = format!("{absolute}/*");
        std::fs::write(
            &grok,
            format!("[profiles.seat]\nread_write = [\"{glob}\"]\n"),
        )
        .unwrap();
        wide(&grok, &glob, "may cover");
        std::fs::write(
            &grok,
            format!("[profiles.seat]\nread_write = [\"{}\"]\n", own.display()),
        )
        .unwrap();
        narrow();
    }

    /// H-5: doctor fails when the state root is writable from a sandboxed
    /// session, through any settings layer.
    #[test]
    fn a_writable_state_root_fails_on_its_own_line() {
        let dir = tempfile::tempdir().unwrap();
        let host = host(dir.path());
        let (status, message) = report(&host, Some(&host.root.join(".codeflow-home")), &[]);
        assert_eq!(status, Status::Fail, "{message}");
        assert!(
            message.contains("state root: `") && message.contains("inside the project"),
            "{message}"
        );
        assert!(message.contains("text rule: strict"), "{message}");
        let (status, message) =
            report(&host, Some(&dir.path().join("home/.codeflow/locks/x")), &[]);
        assert_eq!(status, Status::Fail, "{message}");
        assert!(message.contains("~/.codeflow/locks"), "{message}");
        // A grant in the user layer counts.
        let user = dir.path().join("home/.claude/settings.json");
        std::fs::create_dir_all(user.parent().unwrap()).unwrap();
        let state = dir.path().join("state");
        std::fs::write(
            &user,
            serde_json::json!({"sandbox":{"filesystem":{"allowWrite":[state.display().to_string()]}}})
                .to_string(),
        )
        .unwrap();
        let (status, message) = report(&host, Some(&state), &[]);
        assert_eq!(status, Status::Fail, "{message}");
        assert!(
            message.contains("under the sandbox write grant"),
            "{message}"
        );
        // An additional directory, a relative grant and the temporary
        // directory each count; a state root reached by none is not
        // claimed unwritable.
        let extra = dir.path().join("extra");
        std::fs::write(
            &user,
            serde_json::json!({"permissions":{"additionalDirectories":[extra.display().to_string()]}})
                .to_string(),
        )
        .unwrap();
        let (status, message) = report(&host, Some(&extra.join("state")), &[]);
        assert_eq!(status, Status::Fail, "{message}");
        std::fs::write(
            &user,
            serde_json::json!({"sandbox":{"filesystem":{"allowWrite":["state"]}}}).to_string(),
        )
        .unwrap();
        let (status, message) = report(&host, Some(&state), &[]);
        assert_eq!(status, Status::Fail, "{message}");
        assert!(message.contains("is relative"), "{message}");
        std::fs::remove_file(&user).unwrap();
        let (status, message) = report(&host, Some(&state), &[dir.path().to_path_buf()]);
        assert_eq!(status, Status::Fail, "{message}");
        assert!(message.contains("temporary directory"), "{message}");
        let (status, message) = report(&host, Some(&state), &[]);
        assert!(matches!(status, Status::Note(_)), "{message}");
        assert!(
            message.contains("no Claude Code write grant read here reaches")
                && message.contains("Codex and Grok grants are not checked")
                && !message.contains("not writable"),
            "{message}"
        );
    }

    /// The report for `host` and the state root `home` while the project
    /// file `file` holds `text`; the file is removed after.
    fn with_file(host: &Host, home: &Path, file: &str, text: &[u8]) -> (Status, String) {
        let path = host.root.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        let result = report(host, Some(home), &[]);
        std::fs::remove_file(&path).unwrap();
        result
    }

    /// A Codex profile `seat` that writes `key`, a TOML literal string.
    fn codex_write(key: &str) -> Vec<u8> {
        format!("[permissions.seat.filesystem]\n'{key}' = \"write\"\n").into_bytes()
    }

    /// A Grok profile `seat` whose `read_write` holds `entry`.
    fn grok_write(entry: &str) -> Vec<u8> {
        format!("[profiles.seat]\nread_write = ['{entry}']\n").into_bytes()
    }

    /// Claude settings whose `allowWrite` holds `entry`.
    fn claude_write(entry: &str) -> Vec<u8> {
        serde_json::json!({"sandbox":{"filesystem":{"allowWrite":[entry]}}})
            .to_string()
            .into_bytes()
    }

    /// Asserts a warning whose lines hold `words`.
    #[track_caller]
    fn warns((status, message): (Status, String), words: &str) {
        assert!(matches!(status, Status::Warn(_)), "{status:?}: {message}");
        assert!(message.contains(words), "{words}: {message}");
    }

    /// TSK-1635 review F-1 and F-4: a `..` in a grant is resolved before it
    /// is compared, in a literal grant or before a pattern, and a `..` after
    /// a pattern is never exempt, even inside the repository's own folder.
    #[test]
    fn parent_segments_in_a_grant_are_resolved() {
        let dir = tempfile::tempdir().unwrap();
        let host = host(dir.path());
        let (home, all, own) = evidence(&host);
        let user = host.home.clone().unwrap();
        let codex = ".codex/config.toml";
        let whole = format!("writes the whole gate-runs folder `{}`", all.display());
        for key in [
            "~/.codeflow/locks/../gate-runs".to_string(),
            "~/.codeflow/gate-runs/sub/..".to_string(),
            "~/tmp/..".to_string(),
            format!("{}/.codeflow/locks/../gate-runs", user.display()),
        ] {
            warns(with_file(&host, &home, codex, &codex_write(&key)), &whole);
        }
        let pattern = "may cover the whole gate-runs folder";
        let after = format!("{}/*/../..", own.display());
        for key in [
            "~/.codeflow/locks/../gate-runs/*",
            "~/.cache/*/../../.codeflow/gate-runs",
            &after,
        ] {
            warns(with_file(&host, &home, codex, &codex_write(key)), pattern);
        }
        // A Claude grant with a `..` after a pattern also leaves the state
        // root unsure, which fails.
        let local = ".claude/settings.local.json";
        for entry in [&after, "~/.cache/*/../../.codeflow/gate-runs"] {
            let (status, message) = with_file(&host, &home, local, &claude_write(entry));
            assert_eq!(status, Status::Fail, "{message}");
            assert!(
                message.contains(pattern) && message.contains("cannot be established"),
                "{message}"
            );
        }
        warns(
            with_file(
                &host,
                &home,
                local,
                &claude_write("~/.codeflow/locks/../gate-runs"),
            ),
            "grants writes to the whole gate-runs folder",
        );
        warns(
            with_file(&host, &home, ".grok/sandbox.toml", &grok_write(&after)),
            pattern,
        );
    }

    /// TSK-1635 review F-2: a Codex or Grok file that is not valid TOML,
    /// not text, not a regular file or a dangling link fails the check,
    /// and the check never says no grant covers the folder.
    #[test]
    fn a_harness_file_that_cannot_be_read_fails() {
        let dir = tempfile::tempdir().unwrap();
        let host = host(dir.path());
        let (home, _, _) = evidence(&host);
        let fails = |(status, message): (Status, String), words: &str| {
            assert_eq!(status, Status::Fail, "{message}");
            assert!(
                message.contains(words) && !message.contains("no write grant read here covers"),
                "{words}: {message}"
            );
        };
        for file in [".codex/config.toml", ".grok/sandbox.toml"] {
            fails(
                with_file(&host, &home, file, b"[profiles\n"),
                "is not valid TOML",
            );
            fails(
                with_file(&host, &home, file, &[0xff, 0xfe, 0x0a]),
                "cannot be read",
            );
            let path = host.root.join(file);
            std::fs::create_dir_all(&path).unwrap();
            fails(report(&host, Some(&home), &[]), "cannot be read");
            std::fs::remove_dir(&path).unwrap();
            #[cfg(unix)]
            {
                std::os::unix::fs::symlink(host.root.join("missing.toml"), &path).unwrap();
                fails(report(&host, Some(&home), &[]), "cannot be read");
                std::fs::remove_file(&path).unwrap();
            }
        }
    }

    /// TSK-1635 review F-2: with the state root outside the home folder, a
    /// Codex profile's absolute grant on its gate-runs folder, or on `/`,
    /// is still found.
    #[test]
    fn a_state_root_outside_the_home_folder_keeps_the_codex_check() {
        let dir = tempfile::tempdir().unwrap();
        let host = host(dir.path());
        let state = dir.path().join("custom/codeflow");
        let all = state.join("gate-runs");
        let whole = format!("writes the whole gate-runs folder `{}`", all.display());
        for key in [all.display().to_string(), "/".to_string()] {
            warns(
                with_file(&host, &state, ".codex/config.toml", &codex_write(&key)),
                &whole,
            );
        }
        let (status, message) = with_file(
            &host,
            &state,
            ".codex/config.toml",
            &codex_write("~/.codeflow/gate-runs"),
        );
        assert!(matches!(status, Status::Note(_)), "{status:?}: {message}");
    }

    /// TSK-1635 review F-3: two spellings of one folder at the same depth
    /// in one profile, one writing and one reading, count as a write.
    #[test]
    fn an_equal_depth_conflict_counts_as_a_write() {
        let dir = tempfile::tempdir().unwrap();
        let host = host(dir.path());
        let (home, all, _) = evidence(&host);
        let user = host.home.clone().unwrap();
        let whole = format!("writes the whole gate-runs folder `{}`", all.display());
        for (tilde, absolute) in [("write", "read"), ("read", "write")] {
            let text = format!(
                "[permissions.seat.filesystem]\n'~/.codeflow/gate-runs' = \"{tilde}\"\n'{}/.codeflow/gate-runs/' = \"{absolute}\"\n",
                user.display()
            );
            warns(
                with_file(&host, &home, ".codex/config.toml", text.as_bytes()),
                &whole,
            );
        }
    }

    /// TSK-1635 review F-5: a Windows home with drive-letter and backslash
    /// grants, in each harness, is read as Windows reads it.
    #[test]
    fn windows_spellings_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let mut host = host(dir.path());
        let user = PathBuf::from(r"C:\Users\someone");
        host.home = Some(user.clone());
        let home = user.join(".codeflow");
        let codex = ".codex/config.toml";
        let writes = "writes the whole gate-runs folder";
        for key in [
            r"C:\Users\someone\.codeflow\gate-runs",
            r"~\.codeflow\gate-runs",
            "C:/Users/someone/.codeflow",
        ] {
            warns(with_file(&host, &home, codex, &codex_write(key)), writes);
        }
        warns(
            with_file(
                &host,
                &home,
                codex,
                &codex_write(r"C:\Users\someone\.codeflow\gate-runs\*"),
            ),
            "may cover the whole gate-runs folder",
        );
        let local = ".claude/settings.local.json";
        for entry in [
            r"~\.codeflow\gate-runs",
            r"C:\Users\someone\.codeflow\gate-runs",
        ] {
            warns(
                with_file(&host, &home, local, &claude_write(entry)),
                "grants writes to the whole gate-runs folder",
            );
        }
        warns(
            with_file(
                &host,
                &home,
                ".grok/sandbox.toml",
                &grok_write(r"C:\Users\someone\.codeflow\gate-runs"),
            ),
            "grants writes to the whole gate-runs folder",
        );
    }

    /// TSK-1635 review F-6: the check says it reads spellings only, and a
    /// `$HOME`, `${HOME}` or `~user` grant is reported as unresolved in
    /// every harness.
    #[test]
    fn unexpanded_home_spellings_are_unresolved() {
        let dir = tempfile::tempdir().unwrap();
        let host = host(dir.path());
        let (home, _, _) = evidence(&host);
        let (_, message) = report(&host, Some(&home), &[]);
        assert!(message.contains("lexically"), "{message}");
        let unresolved = "may cover the whole gate-runs folder";
        for entry in [
            "$HOME/.codeflow/gate-runs",
            "${HOME}/.codeflow/gate-runs",
            "~someone/.codeflow/gate-runs",
        ] {
            warns(
                with_file(&host, &home, ".codex/config.toml", &codex_write(entry)),
                unresolved,
            );
            warns(
                with_file(&host, &home, ".grok/sandbox.toml", &grok_write(entry)),
                unresolved,
            );
            let (status, message) = with_file(
                &host,
                &home,
                ".claude/settings.local.json",
                &claude_write(entry),
            );
            assert_eq!(status, Status::Fail, "{message}");
            assert!(
                message.contains("does not expand") && message.contains(unresolved),
                "{message}"
            );
        }
    }

    /// TSK-1635 review F-7: a pattern inside the repository's own folder is
    /// no finding in a Codex profile, as in Claude and Grok settings.
    #[test]
    fn a_codex_pattern_in_the_own_folder_is_no_finding() {
        let dir = tempfile::tempdir().unwrap();
        let host = host(dir.path());
        let (home, _, own) = evidence(&host);
        let user = host.home.clone().unwrap();
        let own_tilde = format!("~/{}", own.strip_prefix(&user).unwrap().display());
        for key in [format!("{}/*", own.display()), format!("{own_tilde}/**")] {
            let (status, message) =
                with_file(&host, &home, ".codex/config.toml", &codex_write(&key));
            assert!(matches!(status, Status::Note(_)), "{status:?}: {message}");
        }
    }

    /// TSK-1635 review F-9: a bare `~` names the home folder, and is
    /// unresolved when the home folder is unknown.
    #[test]
    fn a_bare_tilde_names_the_home_folder() {
        let dir = tempfile::tempdir().unwrap();
        let mut host = host(dir.path());
        assert_eq!(claude_grant_path(&host, "~").ok(), host.home.clone());
        host.home = None;
        assert!(matches!(
            claude_grant_path(&host, "~"),
            Err(Unresolved::NoHome)
        ));
    }

    /// TSK-1635 review F-9: a grant on an ancestor of the state root fails
    /// the check, and the failure outranks the gate-runs warning it also
    /// carries.
    #[test]
    fn an_ancestor_grant_fails_before_it_warns() {
        let dir = tempfile::tempdir().unwrap();
        let host = host(dir.path());
        let (home, _, _) = evidence(&host);
        let (status, message) = with_file(
            &host,
            &home,
            ".claude/settings.local.json",
            &claude_write("~/.codeflow"),
        );
        assert_eq!(status, Status::Fail, "{message}");
        assert!(
            message.contains("under the sandbox write grant `~/.codeflow`")
                && message.contains("grants writes to the whole gate-runs folder"),
            "{message}"
        );
    }

    /// TSK-1635 review F-9: an `additionalDirectories` entry and a grant in
    /// the user's own settings layer are findings too.
    #[test]
    fn additional_directories_and_the_user_layer_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let host = host(dir.path());
        let (home, _, _) = evidence(&host);
        let extra =
            serde_json::json!({"permissions":{"additionalDirectories":["~/.codeflow/gate-runs"]}})
                .to_string();
        warns(
            with_file(
                &host,
                &home,
                ".claude/settings.local.json",
                extra.as_bytes(),
            ),
            "`~/.codeflow/gate-runs` in",
        );
        let user = host.home.clone().unwrap().join(".claude/settings.json");
        std::fs::create_dir_all(user.parent().unwrap()).unwrap();
        std::fs::write(&user, claude_write("~/.codeflow/gate-runs/")).unwrap();
        warns(
            report(&host, Some(&home), &[]),
            &format!("`{}`", user.display()),
        );
    }
}
