//! Read the configuration a Git invocation will use, without running an alias,
//! pager, hook or transport. Git owns precedence and conditional-include syntax.
//! Its include-depth bound, our output limit and deadline bound the read.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use crate::hooks::guard_deadline::GUARD_GIT_READ_SECS;

pub(crate) type Environment = BTreeMap<String, String>;
type ConfigValue<'a> = (&'a str, &'a str, &'a [u8]);

#[derive(Debug)]
struct Entry {
    scope: String,
    origin: String,
    key: Vec<u8>,
    value: Option<Vec<u8>>,
}

#[derive(Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) struct Include {
    /// The canonical file, for inventory and deduplication.
    pub(crate) path: PathBuf,
    /// The spelling Git reads the file by: the include value resolved
    /// against the including file's own spelling. Relative includes inside
    /// it resolve from this path's directory, not the canonical one.
    pub(crate) logical: PathBuf,
    pub(crate) missing: bool,
    /// The `includeIf` condition, or `None` for a plain `include.path`.
    pub(crate) condition: Option<String>,
}

#[derive(Debug)]
pub(crate) struct EffectiveConfig {
    entries: Vec<Entry>,
    /// Files contributing values, resolved from Git's reported origin directory.
    pub(crate) sources: Vec<PathBuf>,
    /// Includes named by the files Git read, including inactive conditions.
    pub(crate) includes: Vec<Include>,
}

impl EffectiveConfig {
    /// Effective key names, without exposing or executing their values.
    pub(crate) fn keys(&self) -> Result<Vec<&str>, String> {
        let mut keys = self
            .entries
            .iter()
            .map(|entry| {
                std::str::from_utf8(&entry.key)
                    .map_err(|_| "cannot verify Git configuration: a key is not UTF-8".to_string())
            })
            .collect::<Result<Vec<_>, _>>()?;
        keys.sort_unstable();
        keys.dedup();
        Ok(keys)
    }

    pub(crate) fn get(&self, key: &str) -> Result<Option<&str>, String> {
        self.get_all(key)
            .last()
            .map(|(_, _, value)| {
                std::str::from_utf8(value)
                    .map_err(|_| format!("cannot verify Git configuration: {key} is not UTF-8"))
            })
            .transpose()
    }

    /// All raw values in Git's precedence order, with their scope and origin.
    pub(crate) fn get_all(&self, key: &str) -> Vec<ConfigValue<'_>> {
        // Git folds section and variable names, but preserves subsection case.
        let mut key = key.as_bytes().to_vec();
        if let Some(first) = key.iter().position(|byte| *byte == b'.') {
            let last = key.iter().rposition(|byte| *byte == b'.').unwrap_or(first);
            key[..first].make_ascii_lowercase();
            key[last + 1..].make_ascii_lowercase();
        }
        self.entries
            .iter()
            .filter(|entry| entry.key == key)
            .map(|entry| {
                (
                    entry.scope.as_str(),
                    entry.origin.as_str(),
                    entry.value.as_deref().unwrap_or(b"true"),
                )
            })
            .collect()
    }

    /// Every entry in Git's precedence order, as its key (section and
    /// variable folded, subsection as written) and its raw value; `None` for
    /// a key written without `=`.
    pub(crate) fn entries(&self) -> impl Iterator<Item = (&[u8], Option<&[u8]>)> {
        self.entries
            .iter()
            .map(|entry| (entry.key.as_slice(), entry.value.as_deref()))
    }

    pub(crate) fn boolean(&self, key: &str) -> Result<bool, String> {
        match self.get(key)? {
            None => Ok(false),
            Some(value) => super::git::config_boolean(value)
                .ok_or_else(|| format!("cannot verify Git configuration: {key} is not a boolean")),
        }
    }
}

/// The value of an [`Environment`] entry that removes the variable from the
/// reading's child process, for a command whose launcher removes it
/// (`env -u NAME`, `env -i`). No real value holds a NUL byte.
pub(crate) const UNSET: &str = "\0";

/// Give `command` the entries of `environment`, removing each [`UNSET`] one.
fn apply_environment(command: &mut std::process::Command, environment: &Environment) {
    for (name, value) in environment {
        if value == UNSET {
            command.env_remove(name);
        } else {
            command.env(name, value);
        }
    }
}

fn validate_environment(environment: &Environment) -> Result<(), String> {
    for name in environment.keys() {
        if !(name.starts_with("GIT_CONFIG_")
            || matches!(
                name.as_str(),
                "GIT_DIR"
                    | "GIT_WORK_TREE"
                    | "GIT_COMMON_DIR"
                    | "HOME"
                    | "XDG_CONFIG_HOME"
                    | "GIT_CEILING_DIRECTORIES"
            ))
        {
            return Err(format!(
                "cannot verify Git configuration: unsupported environment variable {name}"
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
thread_local! {
    /// How many effective-configuration reads [`read`] made on this thread,
    /// for tests that prove a refusal comes before any read.
    pub(crate) static READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// When one reading of Git's state has to end. [`bounded_output`] takes
/// nothing else and only [`ReadingDeadline::start`] makes one, so every
/// reading has the one declared limit, [`GUARD_GIT_READ_SECS`].
#[derive(Clone, Copy)]
pub(crate) struct ReadingDeadline(Instant);

impl ReadingDeadline {
    /// The deadline of a reading that starts now.
    pub(crate) fn start() -> Self {
        Self(Instant::now() + Duration::from_secs(GUARD_GIT_READ_SECS))
    }

    fn left(self) -> Duration {
        self.0.saturating_duration_since(Instant::now())
    }

    fn is_over(self) -> bool {
        self.left().is_zero()
    }
}

/// The refusal of a reading whose Git child outlived the deadline.
fn child_exceeded() -> String {
    format!("cannot verify Git configuration: child exceeded {GUARD_GIT_READ_SECS} seconds")
}

/// `globals` contains only the options before the Git subcommand. Environment
/// entries are allowlisted literal command-local assignments; inherited native
/// bytes stay in the child environment. Unresolved shell expressions must be
/// refused by the caller before reaching this reader.
pub(crate) fn read(
    cwd: &Path,
    globals: &[String],
    environment: &Environment,
) -> Result<EffectiveConfig, String> {
    #[cfg(test)]
    READS.with(|reads| reads.set(reads.get() + 1));
    let deadline = ReadingDeadline::start();
    validate_environment(environment)?;
    let mut command = crate::git::command();
    command.current_dir(cwd).stdin(Stdio::null());
    apply_environment(&mut command, environment);
    // GIT_CONFIG selects a file only for `git config`, not for the command
    // being judged. Keep the runtime configuration environment intact.
    command.env_remove("GIT_CONFIG");
    let mut directory = with_globals(&mut command, cwd, globals)?;
    // Git reports relative file origins from its discovered repository root,
    // not necessarily the caller's directory. Probe with the identical globals
    // and environment. Outside a repository config still works from cwd.
    let mut location = crate::git::command();
    apply_environment(&mut location, environment);
    location
        .current_dir(cwd)
        .env_remove("GIT_CONFIG")
        .stdin(Stdio::null())
        .args(command.get_args())
        .args(["rev-parse", "--show-prefix"]);
    directory = directory.canonicalize().unwrap_or(directory);
    if let Ok(prefix) = bounded_output(&mut location, deadline) {
        for _ in prefix.split(|byte| *byte == b'/').skip(1) {
            directory.pop();
        }
    }
    command.args([
        "--no-pager",
        "config",
        "--null",
        "--list",
        "--show-origin",
        "--show-scope",
        "--includes",
    ]);
    let bytes = bounded_output(&mut command, deadline)?;
    parse(&bytes, &directory, environment, deadline)
}

fn parse(
    bytes: &[u8],
    directory: &Path,
    environment: &Environment,
    deadline: ReadingDeadline,
) -> Result<EffectiveConfig, String> {
    if !bytes.is_empty() && !bytes.ends_with(&[0]) {
        return Err("cannot verify Git configuration: incomplete output".into());
    }
    let mut fields = bytes
        .strip_suffix(&[0])
        .unwrap_or(bytes)
        .split(|byte| *byte == 0);
    let mut entries = Vec::new();
    let mut includes = Vec::new();
    let mut sources = Vec::new();
    let mut prefix = None;
    while let Some(scope) = fields.next() {
        if scope.is_empty() && bytes.is_empty() {
            break;
        }
        let origin = fields
            .next()
            .ok_or("cannot verify Git configuration: missing origin")?;
        let scope = std::str::from_utf8(scope)
            .map_err(|_| "cannot verify Git configuration: scope is not UTF-8")?;
        let origin = std::str::from_utf8(origin)
            .map_err(|_| "cannot verify Git configuration: origin is not UTF-8")?;
        if let Some(file) = origin.strip_prefix("file:") {
            sources.push(directory.join(file));
        }
        let entry = fields
            .next()
            .ok_or("cannot verify Git configuration: incomplete output")?;
        // Git forbids newlines and NUL in keys; values may contain newlines.
        let mut parts = entry.splitn(2, |byte| *byte == b'\n');
        let key = parts
            .next()
            .ok_or("cannot verify Git configuration: missing key")?;
        let value = parts.next();
        if super::git::is_include_key(key) {
            let value = value.ok_or("cannot verify Git configuration: include has no path")?;
            let value = std::str::from_utf8(value)
                .map_err(|_| "cannot verify Git configuration: include path is not UTF-8")?;
            let path = include_path(value, origin, directory, environment, &mut prefix, deadline)?;
            // Git silently skips missing includes. Keep absence explicit, even
            // for an inactive condition: a later branch may activate it.
            let missing = match std::fs::metadata(&path) {
                Ok(metadata) if metadata.is_file() => false,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
                Ok(_) => {
                    return Err(format!(
                        "cannot verify Git configuration include {}: not a regular file",
                        path.display()
                    ))
                }
                Err(error) => {
                    return Err(format!(
                        "cannot verify Git configuration include {}: {error}",
                        path.display()
                    ))
                }
            };
            let logical = path.clone();
            let path = path.canonicalize().unwrap_or(path);
            let condition = match key
                .strip_prefix(b"includeif.")
                .and_then(|rest| rest.strip_suffix(b".path"))
            {
                Some(condition) => Some(
                    std::str::from_utf8(condition)
                        .map_err(|_| {
                            "cannot verify Git configuration: an include condition is not UTF-8"
                        })?
                        .to_string(),
                ),
                None => None,
            };
            includes.push(Include {
                path,
                logical,
                missing,
                condition,
            });
            if includes.len() > 128 {
                return Err("cannot verify Git configuration: more than 128 includes".into());
            }
        }
        entries.push(Entry {
            scope: scope.into(),
            origin: origin.into(),
            key: key.to_vec(),
            value: value.map(<[u8]>::to_vec),
        });
    }
    includes.sort();
    includes.dedup();
    sources.sort();
    sources.dedup();
    Ok(EffectiveConfig {
        entries,
        sources,
        includes,
    })
}

/// Read one configuration file and the files it includes, as Git reads
/// `git config --file`. Used for an include whose condition the caller
/// cannot evaluate yet, such as one keyed on a worktree that does not exist.
pub(crate) fn read_file(path: &Path, environment: &Environment) -> Result<EffectiveConfig, String> {
    let deadline = ReadingDeadline::start();
    validate_environment(environment)?;
    // Include paths are canonical; Git on Windows does not accept the
    // verbatim `\\?\` spelling that canonicalization produces there.
    let path = &crate::portable_path::without_verbatim(path.to_path_buf());
    let directory = path
        .parent()
        .ok_or("cannot verify Git configuration: include file has no parent")?;
    let mut command = crate::git::command();
    apply_environment(&mut command, environment);
    command
        .current_dir(directory)
        .env_remove("GIT_CONFIG")
        .stdin(Stdio::null())
        .arg("--no-pager")
        .arg("config")
        .arg("--file")
        .arg(path)
        .args([
            "--null",
            "--list",
            "--show-origin",
            "--show-scope",
            "--includes",
        ]);
    let bytes = bounded_output(&mut command, deadline)?;
    parse(&bytes, directory, environment, deadline)
}

/// Git's runtime prefix (`%(prefix)/`), resolved by Git itself without reading
/// any configuration file. Uses [`crate::git::judging_command`] (which wraps
/// [`crate::git::command`] with the same inherited `PATH`/`GIT_EXEC_PATH` while
/// stripping `GIT_CONFIG_*` and repo-location overrides) because
/// [`validate_environment`] rejects `PATH`/`GIT_EXEC_PATH`.
fn runtime_prefix(deadline: ReadingDeadline) -> Result<PathBuf, String> {
    let mut command = crate::git::judging_command();
    command.env_remove("GIT_CONFIG").stdin(Stdio::null()).args([
        "--no-pager",
        "config",
        "--file",
        "-",
        "--null",
        "--type=path",
        "--default=%(prefix)/",
        "--get",
        "codeflow.prefix",
    ]);
    let bytes = bounded_output(&mut command, deadline)?;
    let bytes = bytes
        .strip_suffix(&[0])
        .ok_or("cannot verify Git configuration: incomplete prefix output")?;
    let prefix = std::str::from_utf8(bytes)
        .map_err(|_| "cannot verify Git configuration: Git runtime prefix is not UTF-8")?;
    if prefix.is_empty() || prefix.contains('\0') {
        return Err("cannot verify Git configuration: empty Git runtime prefix".into());
    }
    let path = PathBuf::from(prefix);
    if !path.is_absolute() {
        return Err("cannot verify Git configuration: Git runtime prefix is not absolute".into());
    }
    Ok(path)
}

fn include_path(
    value: &str,
    origin: &str,
    cwd: &Path,
    environment: &Environment,
    prefix: &mut Option<PathBuf>,
    deadline: ReadingDeadline,
) -> Result<PathBuf, String> {
    if let Some(rest) = value.strip_prefix("~/") {
        let mut home = match environment.get("HOME") {
            Some(home) if home == UNSET => None,
            Some(home) => Some(std::ffi::OsString::from(home)),
            None => std::env::var_os("HOME"),
        }
        .ok_or("cannot verify Git configuration: include needs HOME")?;
        // Git's `interpolate_path` concatenates `HOME`, `'/'`, and `rest`
        // literally; `Path::join` would discard `HOME` when `rest` is absolute
        // (e.g. `~//abs/path` stays under `HOME` in Git).
        home.push("/");
        home.push(rest);
        return Ok(PathBuf::from(home));
    }
    if let Some(rest) = value.strip_prefix("%(prefix)/") {
        let base = match prefix.as_ref() {
            Some(base) => base,
            None => prefix.insert(runtime_prefix(deadline)?),
        };
        // Git's `interpolate_path` passes `rest` to `system_path(rest)`, which
        // returns `rest` directly when `is_absolute_path(rest)` is true
        // (`%(prefix)//abs/path` loads `/abs/path`, matching `Path::join`).
        return Ok(base.join(rest));
    }
    if value.starts_with('~') || value.starts_with("%(") {
        return Err(format!(
            "cannot verify Git configuration: include path {value} uses unsupported interpolation"
        ));
    }
    let path = Path::new(value);
    if path.is_absolute() {
        return Ok(path.to_path_buf());
    }
    let file = origin
        .strip_prefix("file:")
        .ok_or("cannot verify Git configuration: relative include has no source file")?;
    let source = cwd.join(file);
    Ok(source
        .parent()
        .ok_or("cannot verify Git configuration: include source has no parent")?
        .join(path))
}

/// Add `globals`, the options before the Git subcommand, to `command` as Git
/// reads them, and return the directory Git starts in. An option the
/// reader does not support refuses.
fn with_globals(
    command: &mut std::process::Command,
    cwd: &Path,
    globals: &[String],
) -> Result<PathBuf, String> {
    let mut directory = cwd.to_path_buf();
    let mut at = 0;
    while at < globals.len() {
        let arg = globals[at].as_str();
        if super::git::GLOBAL_VALUE_OPTIONS.contains(&arg) {
            let value = globals
                .get(at + 1)
                .ok_or("cannot verify Git configuration: missing global-option value")?;
            if arg == "-C" {
                directory = directory.join(value);
            }
            command.args([arg, value]);
            at += 2;
        } else if arg.starts_with("--exec-path=") || matches!(arg, "-p" | "-P") {
            // Configuration and rev-parse are builtins. Do not select an
            // external program or start a pager while inspecting their data.
            at += 1;
        } else if arg.starts_with("-c")
            || arg.starts_with("-C")
            || [
                "--git-dir=",
                "--work-tree=",
                "--namespace=",
                "--config-env=",
                "--attr-source=",
                "--shallow-file=",
            ]
            .iter()
            .any(|prefix| arg.starts_with(prefix))
            || matches!(
                arg,
                "--bare"
                    | "--no-pager"
                    | "--paginate"
                    | "--no-optional-locks"
                    | "--no-replace-objects"
                    | "--literal-pathspecs"
                    | "--glob-pathspecs"
                    | "--noglob-pathspecs"
                    | "--icase-pathspecs"
            )
        {
            if let Some(path) = arg.strip_prefix("-C") {
                directory = directory.join(path);
            }
            // --paginate must not run a configured pager during inspection.
            if arg != "--paginate" {
                command.arg(arg);
            }
            at += 1;
        } else {
            return Err(format!(
                "cannot verify Git configuration: unsupported global option {arg}"
            ));
        }
    }
    Ok(directory)
}

/// The Git directory and work tree Git finds from `cwd` with `globals`
/// (`-C` and `-c` only), as Git reports them: `None` where Git finds no
/// repository with a work tree (TSK-1002 Fable review 13).
pub(crate) fn repository_of(
    cwd: &Path,
    globals: &[String],
) -> Result<Option<(PathBuf, PathBuf)>, String> {
    let deadline = ReadingDeadline::start();
    let mut probe = crate::git::command();
    probe.current_dir(cwd).stdin(Stdio::null());
    with_globals(&mut probe, cwd, globals)?;
    probe.args([
        "--no-pager",
        "rev-parse",
        "--absolute-git-dir",
        "--show-toplevel",
    ]);
    let bytes = match bounded_output(&mut probe, deadline) {
        Ok(bytes) => bytes,
        Err(why) if why.contains("git rejected") => return Ok(None),
        Err(why) => return Err(why),
    };
    let text = String::from_utf8(bytes).map_err(|_| "cannot read the Git repository paths")?;
    let mut lines = text.strip_suffix('\n').unwrap_or(&text).split('\n');
    match (lines.next(), lines.next(), lines.next()) {
        (Some(dir), Some(top), None) if !dir.is_empty() && !top.is_empty() => {
            Ok(Some((PathBuf::from(dir), PathBuf::from(top))))
        }
        _ => Err("cannot read the Git repository paths".into()),
    }
}

pub(crate) fn bounded_output(
    command: &mut std::process::Command,
    deadline: ReadingDeadline,
) -> Result<Vec<u8>, String> {
    const LIMIT: u64 = 4 * 1024 * 1024;
    if deadline.is_over() {
        return Err(child_exceeded());
    }
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("cannot verify Git configuration: {error}"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or("cannot verify Git configuration: no output pipe")?;
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let result = stdout
            .take(LIMIT + 1)
            .read_to_end(&mut bytes)
            .map(|_| bytes);
        let _ = sender.send(result);
    });
    // Each fault has its own reason, so a slow machine is told apart from an
    // answer that is too long or cannot be read.
    let result = match receiver.recv_timeout(deadline.left()) {
        Ok(Ok(bytes)) if bytes.len() as u64 <= LIMIT => Ok(bytes),
        Ok(Ok(_)) => Err("cannot verify Git configuration: output is over 4 MiB".into()),
        Ok(Err(error)) => Err(format!(
            "cannot verify Git configuration: cannot read the output: {error}"
        )),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Err(child_exceeded()),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            Err("cannot verify Git configuration: the output reader stopped".into())
        }
    };
    let bytes = match result {
        Ok(bytes) => bytes,
        Err(why) => {
            let _ = child.kill();
            std::thread::spawn(move || child.wait());
            return Err(why);
        }
    };
    let status = loop {
        if let Some(status) = child
            .try_wait()
            .map_err(|error| format!("cannot verify Git configuration: {error}"))?
        {
            break status;
        }
        if deadline.is_over() {
            let _ = child.kill();
            std::thread::spawn(move || child.wait());
            return Err(child_exceeded());
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    if !status.success() {
        return Err("cannot verify Git configuration: git rejected the configuration (including malformed values or an include loop)".into());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (tempfile::TempDir, Environment) {
        let dir = tempfile::tempdir().unwrap();
        git2::Repository::init(dir.path()).unwrap();
        let environment = Environment::from([
            ("GIT_CONFIG_GLOBAL".into(), "/dev/null".into()),
            ("GIT_CONFIG_SYSTEM".into(), "/dev/null".into()),
            ("GIT_CONFIG_COUNT".into(), "0".into()),
            ("GIT_CONFIG_PARAMETERS".into(), String::new()),
            (
                "GIT_DIR".into(),
                dir.path().join(".git").to_str().unwrap().into(),
            ),
            ("GIT_WORK_TREE".into(), dir.path().to_str().unwrap().into()),
        ]);
        (dir, environment)
    }

    /// The include whose condition is `condition`, `None` for a plain
    /// `include.path`.
    fn include_with<'c>(config: &'c EffectiveConfig, condition: Option<&str>) -> &'c Include {
        config
            .includes
            .iter()
            .find(|inc| inc.condition.as_deref() == condition)
            .unwrap()
    }

    /// The repository's absolute Git directory as Git reports it, escaped
    /// for a quoted `includeIf "gitdir:..."` subsection name.
    #[cfg(unix)]
    fn quoted_git_dir(dir: &Path) -> String {
        let output = crate::git::judging_command()
            .current_dir(dir)
            .args(["rev-parse", "--absolute-git-dir"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout)
            .unwrap()
            .trim_end()
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
    }

    #[test]
    fn lookup_matches_git_key_case_rules() {
        let (dir, env) = fixture();
        let config = read(
            dir.path(),
            &[
                "-c".into(),
                "Alias.Pm=push origin HEAD:main".into(),
                "-c".into(),
                "remote.Mixed.Url=first".into(),
                "-c".into(),
                "remote.mixed.url=second".into(),
            ],
            &env,
        )
        .unwrap();
        assert_eq!(
            config.get("ALIAS.Pm").unwrap(),
            Some("push origin HEAD:main")
        );
        assert_eq!(config.get_all("REMOTE.Mixed.URL")[0].2, b"first");
        assert_eq!(config.get("REMOTE.mixed.URL").unwrap(), Some("second"));
    }

    /// Git takes `-c` only with its setting as the next word: with the
    /// setting attached it stops before reading any configuration, so a
    /// command written that way runs no alias (TSK-1456).
    #[test]
    fn git_takes_a_setting_only_after_a_separate_option() {
        let (dir, env) = fixture();
        let separate = read(dir.path(), &["-c".into(), "k18.probe=yes".into()], &env).unwrap();
        assert_eq!(separate.get("k18.probe").unwrap(), Some("yes"));
        assert!(read(dir.path(), &["-ck18.probe=yes".into()], &env).is_err());
    }

    #[test]
    fn missing_inactive_include_does_not_hide_aliases() {
        let (dir, mut env) = fixture();
        let global = dir.path().join("global");
        std::fs::write(
            &global,
            "[includeIf \"gitdir:/nowhere/work/\"]\n path = missing\n[alias]\n st = status\n",
        )
        .unwrap();
        env.insert("GIT_CONFIG_GLOBAL".into(), global.to_str().unwrap().into());
        let config = read(dir.path(), &[], &env).unwrap();
        assert_eq!(config.get("alias.st").unwrap(), Some("status"));
        assert_eq!(config.includes.len(), 1);
        assert!(config.includes[0].missing);
        assert_eq!(config.includes[0].path, dir.path().join("missing"));
    }

    #[test]
    fn relative_origins_from_subdirectories_match_repository_root() {
        let (dir, mut env) = fixture();
        env.remove("GIT_DIR");
        env.remove("GIT_WORK_TREE");
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("extra"), "[alias]\n st = status\n").unwrap();
        git2::Repository::open(dir.path())
            .unwrap()
            .config()
            .unwrap()
            .set_str("include.path", "../extra")
            .unwrap();
        for (cwd, args) in [
            (dir.path().join("sub"), vec![]),
            (dir.path().to_path_buf(), vec!["-C".into(), "sub".into()]),
        ] {
            let config = read(&cwd, &args, &env).unwrap();
            assert_eq!(config.get("alias.st").unwrap(), Some("status"));
            assert_eq!(
                config.includes[0].path,
                dir.path().join("extra").canonicalize().unwrap()
            );
            assert!(!config.includes[0].missing);
        }
    }

    #[test]
    fn files_environment_and_options_follow_git_precedence() {
        let (dir, mut env) = fixture();
        let global = dir.path().join("global");
        let system = dir.path().join("system");
        std::fs::write(&global, "[alias]\n ship = global\n").unwrap();
        std::fs::write(&system, "[alias]\n system = present\n").unwrap();
        env.insert("GIT_CONFIG_GLOBAL".into(), global.to_str().unwrap().into());
        env.insert("GIT_CONFIG_SYSTEM".into(), system.to_str().unwrap().into());
        let config = read(dir.path(), &[], &env).unwrap();
        assert_eq!(config.get("alias.ship").unwrap(), Some("global"));
        assert_eq!(config.get("alias.system").unwrap(), Some("present"));
        env.insert("GIT_CONFIG_NOSYSTEM".into(), "true".into());
        assert_eq!(
            read(dir.path(), &[], &env)
                .unwrap()
                .get("alias.system")
                .unwrap(),
            None
        );
        env.insert(
            "GIT_CONFIG_PARAMETERS".into(),
            "'alias.ship=parameters'".into(),
        );
        assert_eq!(
            read(dir.path(), &[], &env)
                .unwrap()
                .get("alias.ship")
                .unwrap(),
            Some("parameters")
        );
        env.insert("GIT_CONFIG_COUNT".into(), "1".into());
        env.insert("GIT_CONFIG_KEY_0".into(), "alias.ship".into());
        env.insert("GIT_CONFIG_VALUE_0".into(), "count".into());
        assert_eq!(
            read(dir.path(), &[], &env)
                .unwrap()
                .get("alias.ship")
                .unwrap(),
            Some("parameters")
        );
        env.insert("GIT_CONFIG_PARAMETERS".into(), String::new());
        assert_eq!(
            read(dir.path(), &[], &env)
                .unwrap()
                .get("alias.ship")
                .unwrap(),
            Some("count")
        );
        let args = vec!["-c".into(), "alias.ship=option".into()];
        assert_eq!(
            read(dir.path(), &args, &env)
                .unwrap()
                .get("alias.ship")
                .unwrap(),
            Some("option")
        );
        env.insert("GIT_CONFIG_VALUE_0".into(), "config-env".into());
        let args = vec![
            "-c".into(),
            "alias.ship=earlier".into(),
            "--config-env=alias.ship=GIT_CONFIG_VALUE_0".into(),
        ];
        assert_eq!(
            read(dir.path(), &args, &env)
                .unwrap()
                .get("alias.ship")
                .unwrap(),
            Some("config-env")
        );
    }

    #[test]
    fn includes_and_conditional_includes_are_read_in_the_command_repository() {
        let (dir, mut env) = fixture();
        let global = dir.path().join("global");
        let included = dir.path().join("included");
        let conditional = dir.path().join("conditional");
        std::fs::write(&included, "[alias]\n ship = push origin v9.9.9\n").unwrap();
        std::fs::write(&conditional, "[push]\n followTags = true\n").unwrap();
        let output = crate::git::judging_command()
            .current_dir(dir.path())
            .args(["rev-parse", "--absolute-git-dir"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let git_dir = String::from_utf8(output.stdout).unwrap();
        let git_dir = git_dir
            .trim_end()
            .replace('\\', "\\\\")
            .replace('"', "\\\"");
        std::fs::write(&global, format!("[include]\n path = included\n[includeIf \"gitdir:{git_dir}\"]\n path = conditional\n")).unwrap();
        env.insert("GIT_CONFIG_GLOBAL".into(), global.to_str().unwrap().into());
        let config = read(dir.path(), &[], &env).unwrap();
        assert_eq!(
            config.get("alias.ship").unwrap(),
            Some("push origin v9.9.9")
        );
        assert!(config.boolean("push.followtags").unwrap());
        assert_eq!(config.includes.len(), 2);

        let (other, mut other_env) = fixture();
        other_env.insert("GIT_CONFIG_GLOBAL".into(), global.to_str().unwrap().into());
        let config = read(other.path(), &[], &other_env).unwrap();
        assert_eq!(
            config.get("alias.ship").unwrap(),
            Some("push origin v9.9.9")
        );
        assert!(!config.boolean("push.followtags").unwrap());
    }

    #[test]
    fn include_loops_and_invalid_environment_cannot_be_verified() {
        let (dir, mut env) = fixture();
        let global = dir.path().join("global");
        env.insert("GIT_CONFIG_GLOBAL".into(), global.to_str().unwrap().into());
        std::fs::write(&global, "[include]\n path = global\n").unwrap();
        assert!(read(dir.path(), &[], &env)
            .unwrap_err()
            .contains("cannot verify"));
        std::fs::write(&global, "").unwrap();
        env.insert("GIT_CONFIG_COUNT".into(), "1".into());
        env.insert("GIT_CONFIG_KEY_0".into(), String::new());
        assert!(read(dir.path(), &[], &env).is_err());
        env.insert("GIT_CONFIG_COUNT".into(), "0".into());
        assert!(read(
            dir.path(),
            &["--config-env=alias.ship=MISSING_TSK283".into()],
            &env
        )
        .is_err());
    }

    #[test]
    fn values_retain_scope_origin_and_order() {
        let (dir, mut env) = fixture();
        let global = dir.path().join("global");
        std::fs::write(&global, "[credential]\n helper = fixture-global\n").unwrap();
        env.insert("GIT_CONFIG_GLOBAL".into(), global.to_str().unwrap().into());
        let repo = git2::Repository::open(dir.path()).unwrap();
        repo.config()
            .unwrap()
            .set_str("credential.helper", "fixture-local")
            .unwrap();
        let config = read(dir.path(), &[], &env).unwrap();
        let values = config.get_all("credential.helper");
        assert_eq!(values.len(), 2);
        for ((scope, origin, value), (expected_scope, path, expected_value)) in values.iter().zip([
            ("global", global, b"fixture-global".as_slice()),
            (
                "local",
                dir.path().join(".git/config"),
                b"fixture-local".as_slice(),
            ),
        ]) {
            assert_eq!(*scope, expected_scope);
            assert_eq!(*value, expected_value);
            assert_eq!(
                Path::new(origin.strip_prefix("file:").unwrap())
                    .canonicalize()
                    .unwrap(),
                path.canonicalize().unwrap()
            );
        }
        assert_eq!(
            config.get("credential.helper").unwrap(),
            Some("fixture-local")
        );
    }

    #[test]
    fn single_value_reads_decode_only_the_effective_value() {
        let config = parse(
            b"global\0file:/unused\0alias.st\n\xff\0local\0file:.git/config\0alias.st\nstatus\0",
            Path::new("/unused"),
            &Environment::new(),
            ReadingDeadline::start(),
        )
        .unwrap();
        assert_eq!(config.get("alias.st").unwrap(), Some("status"));
        assert_eq!(config.get_all("alias.st")[0].2, &[0xff]);
    }

    #[test]
    fn child_environment_rejects_unapproved_names_before_spawn() {
        let (dir, base) = fixture();
        for name in [
            "PATH",
            "GIT_EXEC_PATH",
            "LD_PRELOAD",
            "DYLD_INSERT_LIBRARIES",
            "UNRELATED",
        ] {
            let mut env = base.clone();
            env.insert(name.into(), "unused".into());
            let error = read(dir.path(), &[], &env).unwrap_err();
            assert!(
                error.contains(name) && error.contains("cannot verify"),
                "{error}"
            );
        }
    }

    #[test]
    fn oversized_configuration_is_bounded() {
        let (dir, mut env) = fixture();
        let global = dir.path().join("oversized");
        std::fs::write(
            &global,
            format!("[alias]\n large = {}\n", "x".repeat(4 * 1024 * 1024)),
        )
        .unwrap();
        env.insert("GIT_CONFIG_GLOBAL".into(), global.to_str().unwrap().into());
        // The size refuses it, not the time limit.
        assert_eq!(
            read(dir.path(), &[], &env).unwrap_err(),
            "cannot verify Git configuration: output is over 4 MiB"
        );
    }

    #[test]
    fn missing_unconditional_includes_are_empty_and_inventory_is_bounded() {
        let (dir, mut env) = fixture();
        let global = dir.path().join("global");
        env.insert("GIT_CONFIG_GLOBAL".into(), global.to_str().unwrap().into());
        std::fs::write(&global, "[include]\n path = missing\n").unwrap();
        assert!(read(dir.path(), &[], &env).unwrap().includes[0].missing);
        std::fs::write(&global, "[include]\n path = missing\n".repeat(129)).unwrap();
        assert!(read(dir.path(), &[], &env)
            .unwrap_err()
            .contains("128 includes"));
    }

    /// Run `work` on its own thread and fail after a minute, so a call that
    /// lost its own limit fails the test and cannot hold it for ever.
    #[cfg(unix)]
    fn within_a_minute<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(work());
        });
        receiver
            .recv_timeout(Duration::from_secs(60))
            .expect("the call ended by itself within a minute")
    }

    #[cfg(unix)]
    #[test]
    fn fifo_configuration_and_child_exit_share_the_deadline() {
        let (dir, mut env) = fixture();
        let fifo = dir.path().join("blocked-config");
        assert!(std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success());
        env.insert("GIT_CONFIG_GLOBAL".into(), fifo.to_str().unwrap().into());
        // Neither child ever answers: the first waits on the FIFO, the second
        // sleeps for longer than the test waits. Both are refused, and the
        // refusal names the product's limit.
        let exceeded = format!(
            "cannot verify Git configuration: child exceeded {GUARD_GIT_READ_SECS} seconds"
        );
        let root = dir.path().to_path_buf();
        let error = within_a_minute(move || read(&root, &[], &env).map(|_| ()).unwrap_err());
        assert_eq!(error, exceeded);
        let error = within_a_minute(|| {
            let mut child = std::process::Command::new("sh");
            child.args(["-c", "exec 1>&-; exec sleep 120"]);
            bounded_output(&mut child, ReadingDeadline::start()).unwrap_err()
        });
        assert_eq!(error, exceeded);
    }

    #[test]
    fn newline_in_a_subsection_cannot_impersonate_an_alias_key() {
        let (dir, env) = fixture();
        let globals = vec![
            "-c".into(),
            "alias.ship=push origin v9.9.9".into(),
            "-c".into(),
            "alias.ship\npoison.x=log".into(),
        ];
        assert!(read(dir.path(), &globals, &env)
            .unwrap_err()
            .contains("cannot verify"));
    }

    #[test]
    fn prefix_include_resolves_against_git_runtime_prefix() {
        let (dir, mut env) = fixture();
        let prefix = runtime_prefix(ReadingDeadline::start()).unwrap();
        assert!(prefix.is_absolute(), "{}", prefix.display());

        let global = dir.path().join("global");
        std::fs::write(
            &global,
            "[include]\n path = %(prefix)/tsk1696-nonexistent-include\n\
             [includeIf \"gitdir:/nowhere/work/\"]\n path = %(prefix)/tsk1696-inactive-include\n\
             [alias]\n st = status\n",
        )
        .unwrap();
        env.insert("GIT_CONFIG_GLOBAL".into(), global.to_str().unwrap().into());

        let config = read(dir.path(), &[], &env).unwrap();
        assert_eq!(config.get("alias.st").unwrap(), Some("status"));
        assert_eq!(config.includes.len(), 2);
        let unconditional = include_with(&config, None);
        assert!(unconditional.missing);
        assert_eq!(
            unconditional.logical,
            prefix.join("tsk1696-nonexistent-include")
        );
        let conditional = include_with(&config, Some("gitdir:/nowhere/work/"));
        assert!(conditional.missing);
        assert_eq!(conditional.logical, prefix.join("tsk1696-inactive-include"));

        // `read_file` uses the same parser and also resolves `%(prefix)/`.
        let from_file = read_file(&global, &env).unwrap();
        assert_eq!(from_file.includes.len(), 2);
        assert!(from_file
            .includes
            .iter()
            .any(|inc| inc.logical == prefix.join("tsk1696-nonexistent-include")));

        // `%(prefix)/` alone resolves to the prefix directory itself, which must
        // fail closed both when active (rejected by Git) and when inactive
        // (rejected by our regular-file check).
        std::fs::write(&global, "[include]\n path = %(prefix)/\n").unwrap();
        let err = read(dir.path(), &[], &env).unwrap_err();
        assert!(
            err.contains("cannot verify"),
            "expected fail-closed refusal for active directory include, got: {err}"
        );
        std::fs::write(
            &global,
            "[includeIf \"gitdir:/nowhere/work/\"]\n path = %(prefix)/\n",
        )
        .unwrap();
        let err = read(dir.path(), &[], &env).unwrap_err();
        assert!(
            err.contains("not a regular file"),
            "expected non-regular-file refusal for inactive directory include, got: {err}"
        );

        #[cfg(unix)]
        {
            // Traverse from Git's runtime prefix to existing files in the temp
            // directory so Git itself expands %(prefix)/ for both unconditional
            // [include] and active [includeIf] and loads their values.
            let included = dir.path().join("from-prefix.config");
            let cond_included = dir.path().join("cond-prefix.config");
            std::fs::write(&included, "[alias]\n fromprefix = log\n").unwrap();
            std::fs::write(&cond_included, "[push]\n followTags = true\n").unwrap();
            let real_prefix = prefix.canonicalize().unwrap_or_else(|_| prefix.clone());
            let depth = real_prefix
                .components()
                .filter(|c| matches!(c, std::path::Component::Normal(_)))
                .count();
            let up = "../".repeat(depth);
            let rel_included = included.strip_prefix("/").unwrap().to_str().unwrap();
            let rel_cond = cond_included.strip_prefix("/").unwrap().to_str().unwrap();
            let git_dir = quoted_git_dir(dir.path());
            std::fs::write(
                &global,
                format!(
                    "[include]\n path = %(prefix)/{up}{rel_included}\n\
                     [includeIf \"gitdir:{git_dir}\"]\n path = %(prefix)/{up}{rel_cond}\n"
                ),
            )
            .unwrap();
            let config = read(dir.path(), &[], &env).unwrap();
            assert_eq!(config.get("alias.fromprefix").unwrap(), Some("log"));
            assert!(config.boolean("push.followtags").unwrap());
            assert_eq!(config.includes.len(), 2);
            let uncond = include_with(&config, None);
            assert!(!uncond.missing);
            assert_eq!(uncond.path, included.canonicalize().unwrap());
            let cond = include_with(&config, Some(&format!("gitdir:{git_dir}")));
            assert!(!cond.missing);
            assert_eq!(cond.path, cond_included.canonicalize().unwrap());
        }
    }

    #[test]
    fn unsupported_include_interpolations_still_refuse_and_escaped_literal_is_relative() {
        let (dir, mut env) = fixture();
        let global = dir.path().join("global");
        env.insert("GIT_CONFIG_GLOBAL".into(), global.to_str().unwrap().into());

        for (header, value) in [
            ("[include]", "%(other)/extra"),
            ("[include]", "%(prefix)"),
            ("[include]", "%(prefix)extra"),
            ("[includeIf \"gitdir:/nowhere/work/\"]", "%(other)/extra"),
            ("[includeIf \"gitdir:/nowhere/work/\"]", "%(prefix)"),
            ("[includeIf \"gitdir:/nowhere/work/\"]", "~other/extra"),
        ] {
            std::fs::write(&global, format!("{header}\n path = {value}\n")).unwrap();
            let err = read(dir.path(), &[], &env).unwrap_err();
            assert!(err.contains("unsupported interpolation"), "{value}: {err}");
        }

        // Unconditional `[include]` with `~other/extra`: Git itself rejects an
        // unknown user before output is parsed, so `read` fails closed, and
        // `parse` refuses `~other/extra` directly if Git does accept a user.
        std::fs::write(&global, "[include]\n path = ~other/extra\n").unwrap();
        let err = read(dir.path(), &[], &env).unwrap_err();
        assert!(err.contains("cannot verify"), "~other/extra: {err}");
        let err = parse(
            b"global\0file:/unused\0include.path\n~other/extra\0",
            dir.path(),
            &env,
            ReadingDeadline::start(),
        )
        .unwrap_err();
        assert!(
            err.contains("unsupported interpolation"),
            "parse ~other/extra: {err}"
        );

        // Per git-config(1), `./%(prefix)/...` is a literal relative path.
        std::fs::write(&global, "[include]\n path = ./%(prefix)/extra\n").unwrap();
        let config = read(dir.path(), &[], &env).unwrap();
        assert_eq!(config.includes.len(), 1);
        assert!(config.includes[0].missing);
        assert_eq!(
            config.includes[0].logical,
            dir.path().join("./%(prefix)/extra")
        );

        // An expired deadline fails closed when resolving the runtime prefix.
        let err = runtime_prefix(ReadingDeadline(Instant::now())).unwrap_err();
        assert!(
            err.contains("cannot verify") && err.contains("exceeded"),
            "{err}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn double_slash_prefix_and_tilde_includes_match_git_resolution() {
        let (dir, mut env) = fixture();
        let global = dir.path().join("global");
        env.insert("GIT_CONFIG_GLOBAL".into(), global.to_str().unwrap().into());

        let abs_target = dir.path().join("abs-target.config");
        let cond_abs_target = dir.path().join("cond-abs-target.config");
        std::fs::write(&abs_target, "[alias]\n absprefix = status\n").unwrap();
        std::fs::write(&cond_abs_target, "[push]\n followTags = true\n").unwrap();
        let git_dir = quoted_git_dir(dir.path());

        // Git's `system_path(rest)` returns `rest` directly when it is absolute,
        // so `%(prefix)//abs/path` loads `/abs/path` in both [include] and
        // [includeIf] rather than `<prefix>//abs/path`.
        let inactive_abs = dir.path().join("inactive-abs.config");
        std::fs::write(
            &global,
            format!(
                "[include]\n path = %(prefix)/{}\n\
                 [includeIf \"gitdir:{git_dir}\"]\n path = %(prefix)/{}\n\
                 [includeIf \"gitdir:/nowhere/work/\"]\n path = %(prefix)/{}\n",
                abs_target.display(),
                cond_abs_target.display(),
                inactive_abs.display(),
            ),
        )
        .unwrap();
        let config = read(dir.path(), &[], &env).unwrap();
        assert_eq!(config.get("alias.absprefix").unwrap(), Some("status"));
        assert!(config.boolean("push.followtags").unwrap());
        assert_eq!(config.includes.len(), 3);
        let uncond = include_with(&config, None);
        assert!(!uncond.missing);
        assert_eq!(uncond.logical, abs_target);
        assert_eq!(uncond.path, abs_target.canonicalize().unwrap());
        let active_cond = include_with(&config, Some(&format!("gitdir:{git_dir}")));
        assert!(!active_cond.missing);
        assert_eq!(active_cond.logical, cond_abs_target);
        assert_eq!(active_cond.path, cond_abs_target.canonicalize().unwrap());
        let inactive_cond = include_with(&config, Some("gitdir:/nowhere/work/"));
        assert!(inactive_cond.missing);
        assert_eq!(inactive_cond.logical, inactive_abs);

        // By contrast, Git's `~/` expansion concatenates `HOME`, `'/'`, and
        // `rest` literally, so `~//abs/path` stays under `HOME` and does NOT
        // load `/abs/path`.
        let fake_home = dir.path().join("fake-home");
        let under_home = fake_home.join(abs_target.strip_prefix("/").unwrap());
        std::fs::create_dir_all(under_home.parent().unwrap()).unwrap();
        std::fs::write(&under_home, "[alias]\n fromhome = log\n").unwrap();
        env.insert("HOME".into(), fake_home.to_str().unwrap().into());
        std::fs::write(
            &global,
            format!(
                "[include]\n path = ~/{}\n\
                 [includeIf \"gitdir:/nowhere/work/\"]\n path = ~/{}\n",
                abs_target.display(),
                cond_abs_target.display(),
            ),
        )
        .unwrap();
        let config = read(dir.path(), &[], &env).unwrap();
        assert_eq!(config.get("alias.fromhome").unwrap(), Some("log"));
        assert_eq!(config.get("alias.absprefix").unwrap(), None);
        assert_eq!(config.includes.len(), 2);
        let uncond_tilde = include_with(&config, None);
        assert!(!uncond_tilde.missing);
        assert!(
            uncond_tilde.logical.starts_with(&fake_home),
            "expected logical under HOME, got: {}",
            uncond_tilde.logical.display()
        );
        assert_ne!(uncond_tilde.logical, abs_target);
        assert_eq!(uncond_tilde.path, under_home.canonicalize().unwrap());
        let cond_tilde = include_with(&config, Some("gitdir:/nowhere/work/"));
        assert!(cond_tilde.missing);
        assert!(
            cond_tilde.logical.starts_with(&fake_home),
            "expected logical under HOME, got: {}",
            cond_tilde.logical.display()
        );
        assert_ne!(cond_tilde.logical, cond_abs_target);
    }
}
