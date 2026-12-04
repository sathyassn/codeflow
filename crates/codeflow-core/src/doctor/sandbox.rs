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
}

/// How a write grant reaches the whole gate-runs folder.
#[derive(Clone, Copy)]
enum Reach {
    /// It names the folder or an ancestor of it.
    Whole,
    /// It holds a pattern that may cover the folder or every repository's
    /// subfolder, which doctor does not expand.
    Pattern,
}

impl Reach {
    /// The finding line for the grant `entry` in `place`, on `all`.
    fn line(self, entry: &str, place: &str, all: &Path) -> String {
        match self {
            Self::Whole => format!(
                "  `{entry}` in {place} grants writes to the whole gate-runs folder `{}`",
                all.display()
            ),
            Self::Pattern => format!(
                "  `{entry}` in {place} may cover the whole gate-runs folder `{}` or every repository's folder in it, through a pattern doctor does not expand",
                all.display()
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
    let mut lines = vec![format!(
        "gate evidence: a write grant names only this repository's folder `{}`, never the gate-runs folder `{all}`, which holds every repository's run records",
        folders.own.display()
    )];
    let mut found = claude_evidence_grants(host, &folders);
    found.extend(codex_evidence_grants(host, &folders, &mut lines));
    found.extend(grok_evidence_grants(host, &folders, &mut lines));
    let mut files: Vec<String> = Vec::new();
    for (_, file) in &found {
        if !files.contains(file) {
            files.push(file.clone());
        }
    }
    if found.is_empty() {
        lines.push(format!(
            "  no write grant read here covers the whole gate-runs folder `{all}` (Claude Code settings layers, `.codex/config.toml` and `.grok/sandbox.toml` profiles; launch overrides and user-level Codex and Grok files are not read)"
        ));
    } else {
        lines.extend(found.into_iter().map(|(line, _)| line));
        lines.push(
            "  so a session can change every repository's run records on this account".to_string(),
        );
    }
    GateEvidence {
        lines,
        files,
        own: folders.own,
    }
}

/// The Claude Code grants, from every settings layer, that reach the whole
/// gate-runs folder. An entry that cannot be resolved is reported on the
/// state root line.
fn claude_evidence_grants(host: &Host, folders: &Folders) -> Found {
    let (grants, _) = sandbox_state::claude_write_grants(host);
    grants
        .into_iter()
        .filter_map(|(entry, file)| {
            let path = claude_grant_path(host, &entry).ok()?;
            let reach = reach(&path, folders)?;
            Some((reach.line(&entry, &file, &folders.all), file))
        })
        .collect()
}

/// The profiles in the project's `.codex/config.toml` that write the whole
/// gate-runs folder, their `extends` chains merged and the most specific
/// entry deciding, as in the `permissions` check. A file that cannot be
/// judged adds a line to `lines`.
fn codex_evidence_grants(host: &Host, folders: &Folders, lines: &mut Vec<String>) -> Found {
    let path = host.root.join(".codex/config.toml");
    let Ok(text) = crate::bounded_file::read_regular_to_string(&path) else {
        return Vec::new();
    };
    let file = format!("`{}`", path.display());
    let Ok(config) = text.parse::<toml::Table>() else {
        lines.push(format!(
            "  Codex profiles: {file} is not valid TOML, so its grants are not read"
        ));
        return Vec::new();
    };
    let Some(folder) = host
        .home
        .as_deref()
        .and_then(|user| folders.all.strip_prefix(lexical(user)).ok())
    else {
        lines.push(format!(
            "  Codex profiles: not read, since `{}` is not under the home folder",
            folders.all.display()
        ));
        return Vec::new();
    };
    // Codex keys are text, so a folder that is not valid text matches none
    // and is said so, never decoded lossily (issue 79).
    let Some(folder) = folder.to_str() else {
        lines.push(format!(
            "  Codex profiles: not read, since `{}` is not valid UTF-8",
            folders.all.display()
        ));
        return Vec::new();
    };
    let Some(profiles) = config.get("permissions").and_then(toml::Value::as_table) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for name in profiles.keys() {
        let entries = super::codex_profile_entries(profiles, name);
        let words = match super::codex_grant(&entries, folder, host.home.as_deref()) {
            super::CodexGrant::Write => "writes",
            super::CodexGrant::Unresolved => "has an entry doctor does not resolve that may cover",
            super::CodexGrant::NotWrite => continue,
        };
        found.push((
            format!(
                "  Codex profile `{name}` in {file} {words} the whole gate-runs folder `{}`",
                folders.all.display()
            ),
            file.clone(),
        ));
    }
    found
}

/// The `read_write` entries of the profiles in the project's
/// `.grok/sandbox.toml` that reach the whole gate-runs folder. Grok expands
/// no `~`, so a relative entry is taken from the project. A file that cannot
/// be judged adds a line to `lines`.
fn grok_evidence_grants(host: &Host, folders: &Folders, lines: &mut Vec<String>) -> Found {
    let path = host.root.join(".grok/sandbox.toml");
    let Ok(text) = crate::bounded_file::read_regular_to_string(&path) else {
        return Vec::new();
    };
    let file = format!("`{}`", path.display());
    let Ok(config) = text.parse::<toml::Table>() else {
        lines.push(format!(
            "  Grok profiles: {file} is not valid TOML, so its grants are not read"
        ));
        return Vec::new();
    };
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
            if let Some(reach) = reach(&host.root.join(entry), folders) {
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
/// and is not inside the repository's own folder.
fn reach(grant: &Path, folders: &Folders) -> Option<Reach> {
    let Folders { all, own } = folders;
    // The literal folder is every component before the first that holds a
    // pattern character, found in the name's bytes (issue 79).
    let mut dir = PathBuf::new();
    let mut pattern = false;
    for component in grant.components() {
        let bytes = component.as_os_str().as_encoded_bytes();
        if bytes.iter().any(|byte| b"*?[{".contains(byte)) {
            pattern = true;
            break;
        }
        dir.push(component);
    }
    if pattern {
        let dir = lexical(&dir);
        let related = all.starts_with(&dir) || dir.starts_with(all);
        return (related && !dir.starts_with(own)).then_some(Reach::Pattern);
    }
    all.starts_with(lexical(grant)).then_some(Reach::Whole)
}

/// Why a Claude Code write grant names no path doctor can resolve.
enum Unresolved {
    /// It starts with `~/` and the home folder is unknown.
    NoHome,
    /// It is relative.
    Relative,
}

/// The absolute path a Claude Code write grant `entry` names.
fn claude_grant_path(host: &Host, entry: &str) -> Result<PathBuf, Unresolved> {
    if entry == "~" {
        host.home.clone().ok_or(Unresolved::NoHome)
    } else if let Some(rest) = entry.strip_prefix("~/") {
        host.home
            .as_ref()
            .map(|user| user.join(rest))
            .ok_or(Unresolved::NoHome)
    } else if let Some(rest) = entry.strip_prefix("//") {
        Ok(Path::new("/").join(rest))
    } else if entry.starts_with('/') || Path::new(entry).is_absolute() {
        // A Windows drive path is absolute there too.
        Ok(PathBuf::from(entry))
    } else {
        Err(Unresolved::Relative)
    }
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
        };
        if home.starts_with(lexical(&path)) {
            return Ok(Some(format!(
                "`{}` is under the sandbox write grant `{entry}` in {file}",
                home.display()
            )));
        }
    }
    Ok(None)
}

fn lexical(path: &Path) -> PathBuf {
    crate::security::outward::lexical_join(Path::new("/"), path)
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
        // Claude Code: the folder, with a trailing slash, and an ancestor.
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
}
