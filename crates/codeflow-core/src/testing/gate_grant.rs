//! An opt-in gate grant for full runs: when a project or its host requires
//! one, `codeflow test --mode full` starts only with a valid, unexpired
//! grant for the exact commit it gates.
//!
//! **When a grant is required.** Either source turns the requirement on,
//! and neither turns off the other:
//!
//! - `require_gate_grant = true` under `[testing]` in
//!   `.codeflow/project.toml`;
//! - [`REQUIRE_ENV`] set to `1` or `true` in the environment.
//!
//! An unset, empty, `0` or `false` variable leaves the project setting in
//! charge. Any other value, a project file that cannot be read or parsed,
//! or a `[testing]` value of the wrong type refuses the run (fail closed),
//! since the gate cannot tell whether a grant is required.
//!
//! **Where the grant lives.** [`GRANT_FILE_ENV`] names the grant file. The
//! path is never read from the repository, so a committed file cannot name
//! a grant. The file must be outside the repository being gated (a seat
//! can always write its own worktree), a regular file and not a symbolic
//! link, at most [`MAX_GRANT_BYTES`]. Whoever issues grants writes them
//! where the gated seat cannot write; the check does not prove that, and
//! it does not authenticate the issuer.
//!
//! **What a grant says.** One JSON object, unknown fields refused:
//!
//! ```text
//! { "version": 1, "mode": "full", "commit": "<HEAD commit id>",
//!   "expires_at": <Unix seconds> }
//! ```
//!
//! The grant admits a full run only while `commit` equals the gated
//! repository's `HEAD` commit, `expires_at` is in the future, and
//! `expires_at` is at most [`MAX_LIFETIME_SECS`] away, so a grant cannot be
//! made effectively permanent. Other modes never read a grant.

use std::path::{Path, PathBuf};

/// Environment variable that requires a gate grant for full runs.
pub const REQUIRE_ENV: &str = "CODEFLOW_REQUIRE_GATE_GRANT";

/// Environment variable that names the gate grant file.
pub const GRANT_FILE_ENV: &str = "CODEFLOW_GATE_GRANT_FILE";

/// The only grant format this binary reads.
pub const GRANT_VERSION: u64 = 1;

/// Longest time from now that a grant's `expires_at` may lie: one day.
pub const MAX_LIFETIME_SECS: u64 = 24 * 60 * 60;

/// Largest grant file read, in bytes.
pub const MAX_GRANT_BYTES: u64 = 4096;

/// The mode a grant admits.
const GRANTED_MODE: &str = "full";

/// A grant that admitted a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Admitted {
    /// The grant file that was read.
    pub file: PathBuf,
    /// The commit the grant names, equal to the gated `HEAD`.
    pub commit: String,
    /// Seconds until the grant expires, from the check.
    pub expires_in: u64,
}

impl std::fmt::Display for Admitted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "gate grant accepted for commit {} from {}; expires in {}s",
            self.commit,
            self.file.display(),
            self.expires_in
        )
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Grant {
    version: u64,
    mode: String,
    commit: String,
    expires_at: u64,
}

/// Check the gate grant for a `mode` run of the repository at `root`, with
/// the process environment and the system clock.
///
/// Returns `Ok(None)` when no grant applies (another mode, or no
/// requirement), `Ok(Some(_))` when a required grant admits the run.
///
/// # Errors
/// A refusal message naming what is missing or wrong and how to provide
/// it, whenever a grant is required and not proven valid, or the
/// requirement itself cannot be read.
pub fn check_gate_grant(root: &Path, mode: &str) -> Result<Option<Admitted>, String> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| "gate grant refused: the system clock is before 1970".to_string())?
        .as_secs();
    check_gate_grant_with(root, mode, |name| std::env::var_os(name), now)
}

/// [`check_gate_grant`] with the environment read through `var` and the
/// time given as `now` in Unix seconds.
///
/// # Errors
/// As [`check_gate_grant`].
pub fn check_gate_grant_with(
    root: &Path,
    mode: &str,
    var: impl Fn(&str) -> Option<std::ffi::OsString>,
    now: u64,
) -> Result<Option<Admitted>, String> {
    if mode != GRANTED_MODE {
        return Ok(None);
    }
    let Some(source) = required_by(root, &var)? else {
        return Ok(None);
    };
    let refuse = |reason: String| {
        format!(
            "full gate requires a gate grant ({source}): {reason}; ask whoever issues gate \
             grants for this host for one naming this HEAD commit, and set {GRANT_FILE_ENV} \
             to its path"
        )
    };
    let file = match var(GRANT_FILE_ENV) {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => return Err(refuse(format!("{GRANT_FILE_ENV} is not set"))),
    };
    if !file.is_absolute() {
        return Err(refuse(format!(
            "{GRANT_FILE_ENV} must be an absolute path, got {}",
            file.display()
        )));
    }
    outside_repository(root, &file).map_err(&refuse)?;
    let bytes = crate::bounded_file::read_bounded_regular(&file, MAX_GRANT_BYTES).map_err(|e| {
        refuse(format!(
            "cannot read grant {} (a regular file, not a link, of at most {MAX_GRANT_BYTES} \
             bytes): {e}",
            file.display()
        ))
    })?;
    // The parse error is not echoed: it can quote file content.
    let grant: Grant = serde_json::from_slice(&bytes).map_err(|_| {
        refuse(format!(
            "grant {} is malformed; expected one JSON object with exactly version, mode, \
             commit and expires_at",
            file.display()
        ))
    })?;
    if grant.version != GRANT_VERSION {
        return Err(refuse(format!(
            "grant version {} is not supported; expected {GRANT_VERSION}",
            grant.version
        )));
    }
    if grant.mode != GRANTED_MODE {
        return Err(refuse(format!(
            "grant is for mode {}, not {GRANTED_MODE}",
            crate::git::display_text(&grant.mode)
        )));
    }
    if !is_commit_id(&grant.commit) {
        return Err(refuse(
            "grant commit is not a full hexadecimal commit id".to_string(),
        ));
    }
    let head = head_commit(root).map_err(|e| refuse(format!("cannot read HEAD commit: {e}")))?;
    if !grant.commit.eq_ignore_ascii_case(&head) {
        return Err(refuse(format!(
            "grant names commit {}, but HEAD is {head}",
            grant.commit
        )));
    }
    if grant.expires_at <= now {
        return Err(refuse(format!(
            "grant expired {}s ago",
            now - grant.expires_at
        )));
    }
    let expires_in = grant.expires_at - now;
    if expires_in > MAX_LIFETIME_SECS {
        return Err(refuse(format!(
            "grant expires {expires_in}s from now, beyond the {MAX_LIFETIME_SECS}s limit"
        )));
    }
    Ok(Some(Admitted {
        file,
        commit: head,
        expires_in,
    }))
}

/// Which source requires a grant, or `None` when neither does. Both
/// sources are read and validated before either decides, so a malformed
/// value in one refuses even when the other requires a grant.
fn required_by(
    root: &Path,
    var: &impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Result<Option<&'static str>, String> {
    let from_env = match var(REQUIRE_ENV) {
        None => false,
        Some(value) => match value.to_str() {
            Some("1" | "true") => true,
            Some("" | "0" | "false") => false,
            _ => {
                return Err(format!(
                    "gate grant check refused: {REQUIRE_ENV} must be 1, true, 0 or false"
                ))
            }
        },
    };
    let project = crate::hooks::policy::read_project_toml(root)
        .map_err(|e| format!("gate grant check refused: {e}"))?;
    let setting = project
        .as_ref()
        .and_then(|table| table.get("testing"))
        .map(|testing| {
            testing
                .as_table()
                .ok_or("[testing] in .codeflow/project.toml is not a table")
                .map(|table| table.get("require_gate_grant").cloned())
        })
        .transpose()
        .map_err(|e| format!("gate grant check refused: {e}"))?
        .flatten();
    let from_project = match setting {
        None | Some(toml::Value::Boolean(false)) => false,
        Some(toml::Value::Boolean(true)) => true,
        Some(_) => {
            return Err("gate grant check refused: [testing] require_gate_grant in \
                 .codeflow/project.toml must be true or false"
                .to_string())
        }
    };
    Ok(if from_env {
        Some(REQUIRE_ENV)
    } else if from_project {
        Some("[testing] require_gate_grant in .codeflow/project.toml")
    } else {
        None
    })
}

/// Refuse a grant path inside the gated repository, comparing resolved
/// folders so a link above the file cannot hide it.
fn outside_repository(root: &Path, file: &Path) -> Result<(), String> {
    let parent = file
        .parent()
        .ok_or_else(|| format!("grant path {} has no folder", file.display()))?;
    let parent = parent
        .canonicalize()
        .map_err(|e| format!("cannot resolve the folder of grant {}: {e}", file.display()))?;
    let root = root
        .canonicalize()
        .map_err(|e| format!("cannot resolve the repository folder: {e}"))?;
    if parent.starts_with(&root) {
        return Err(format!(
            "grant {} is inside the repository being gated; keep grants outside it",
            file.display()
        ));
    }
    Ok(())
}

fn is_commit_id(text: &str) -> bool {
    matches!(text.len(), 40 | 64) && text.bytes().all(|b| b.is_ascii_hexdigit())
}

fn head_commit(root: &Path) -> Result<String, git2::Error> {
    let repo = git2::Repository::open(root)?;
    let commit = repo.head()?.peel_to_commit()?;
    Ok(commit.id().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::ffi::OsString;

    const NOW: u64 = 1_800_000_000;

    struct Fixture {
        repo: tempfile::TempDir,
        grants: tempfile::TempDir,
        head: String,
    }

    fn fixture(project_toml: Option<&str>) -> Fixture {
        let repo = tempfile::tempdir().unwrap();
        let git = git2::Repository::init(repo.path()).unwrap();
        let signature = git2::Signature::now("t", "t@example.invalid").unwrap();
        let tree = git.treebuilder(None).unwrap().write().unwrap();
        let tree = git.find_tree(tree).unwrap();
        let head = git
            .commit(Some("HEAD"), &signature, &signature, "init", &tree, &[])
            .unwrap()
            .to_string();
        if let Some(text) = project_toml {
            std::fs::create_dir_all(repo.path().join(".codeflow")).unwrap();
            std::fs::write(repo.path().join(".codeflow/project.toml"), text).unwrap();
        }
        Fixture {
            repo,
            grants: tempfile::tempdir().unwrap(),
            head,
        }
    }

    fn grant_json(commit: &str, expires_at: u64) -> String {
        format!(r#"{{"version":1,"mode":"full","commit":"{commit}","expires_at":{expires_at}}}"#)
    }

    fn write_grant(f: &Fixture, text: &str) -> PathBuf {
        let path = f.grants.path().join("grant.json");
        std::fs::write(&path, text).unwrap();
        path
    }

    fn check(
        f: &Fixture,
        mode: &str,
        vars: &[(&str, &OsString)],
    ) -> Result<Option<Admitted>, String> {
        let vars: HashMap<String, OsString> = vars
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).clone()))
            .collect();
        check_gate_grant_with(f.repo.path(), mode, |name| vars.get(name).cloned(), NOW)
    }

    fn required_env(f: &Fixture, grant: Option<&Path>) -> Result<Option<Admitted>, String> {
        let on = OsString::from("1");
        let file = grant.map(|p| p.as_os_str().to_owned());
        let mut vars = vec![(REQUIRE_ENV, &on)];
        if let Some(file) = &file {
            vars.push((GRANT_FILE_ENV, file));
        }
        check(f, "full", &vars)
    }

    // (d) Not configured: the default behaviour stands, even with a stray
    // grant file named.
    #[test]
    fn no_requirement_admits_without_reading_a_grant() {
        let f = fixture(None);
        assert_eq!(check(&f, "full", &[]), Ok(None));
        let f = fixture(Some("tier = \"full\"\n[testing]\n"));
        let junk = OsString::from("/nonexistent/grant.json");
        assert_eq!(check(&f, "full", &[(GRANT_FILE_ENV, &junk)]), Ok(None));
        let f = fixture(Some("[testing]\nrequire_gate_grant = false\n"));
        assert_eq!(check(&f, "full", &[]), Ok(None));
        let off = OsString::from("0");
        assert_eq!(check(&f, "full", &[(REQUIRE_ENV, &off)]), Ok(None));
    }

    #[test]
    fn other_modes_never_need_a_grant() {
        let f = fixture(Some("[testing]\nrequire_gate_grant = true\n"));
        for mode in ["quick", "essential"] {
            assert_eq!(check(&f, mode, &[]), Ok(None));
        }
    }

    // (a) Required and missing.
    #[test]
    fn required_grant_missing_refuses() {
        let f = fixture(Some("[testing]\nrequire_gate_grant = true\n"));
        let error = check(&f, "full", &[]).unwrap_err();
        assert!(error.contains("[testing] require_gate_grant"), "{error}");
        assert!(error.contains(GRANT_FILE_ENV), "{error}");

        let f = fixture(None);
        let error = required_env(&f, None).unwrap_err();
        assert!(error.contains(REQUIRE_ENV), "{error}");

        let absent = f.grants.path().join("absent.json");
        let error = required_env(&f, Some(&absent)).unwrap_err();
        assert!(error.contains("cannot read grant"), "{error}");
    }

    // The environment cannot switch off a project requirement.
    #[test]
    fn environment_cannot_lift_a_project_requirement() {
        let f = fixture(Some("[testing]\nrequire_gate_grant = true\n"));
        let off = OsString::from("0");
        assert!(check(&f, "full", &[(REQUIRE_ENV, &off)]).is_err());
    }

    // (b) Required with an expired or malformed grant.
    #[test]
    fn expired_grant_refuses() {
        let f = fixture(None);
        let grant = write_grant(&f, &grant_json(&f.head, NOW - 1));
        let error = required_env(&f, Some(&grant)).unwrap_err();
        assert!(error.contains("expired 1s ago"), "{error}");
        let grant = write_grant(&f, &grant_json(&f.head, NOW));
        assert!(required_env(&f, Some(&grant))
            .unwrap_err()
            .contains("expired"));
    }

    #[test]
    fn malformed_grants_refuse() {
        let f = fixture(None);
        let other = "0".repeat(40);
        let cases = [
            ("not json".to_string(), "malformed"),
            ("{}".to_string(), "malformed"),
            (
                format!(
                    r#"{{"version":1,"mode":"full","commit":"{}","expires_at":{},"extra":1}}"#,
                    f.head,
                    NOW + 60
                ),
                "malformed",
            ),
            (
                format!(
                    r#"{{"version":2,"mode":"full","commit":"{}","expires_at":{}}}"#,
                    f.head,
                    NOW + 60
                ),
                "version 2",
            ),
            (
                format!(
                    r#"{{"version":1,"mode":"quick","commit":"{}","expires_at":{}}}"#,
                    f.head,
                    NOW + 60
                ),
                "mode quick",
            ),
            (grant_json("HEAD", NOW + 60), "full hexadecimal"),
            (grant_json(&other, NOW + 60), "but HEAD is"),
            (
                grant_json(&f.head, NOW + MAX_LIFETIME_SECS + 1),
                "beyond the",
            ),
        ];
        for (text, want) in cases {
            let grant = write_grant(&f, &text);
            let error = required_env(&f, Some(&grant)).unwrap_err();
            assert!(error.contains(want), "{text}: {error}");
        }
    }

    #[test]
    fn grant_location_is_checked() {
        let f = fixture(None);
        let relative = PathBuf::from("grant.json");
        let error = required_env(&f, Some(&relative)).unwrap_err();
        assert!(error.contains("absolute"), "{error}");

        let inside = f.repo.path().join("grant.json");
        std::fs::write(&inside, grant_json(&f.head, NOW + 60)).unwrap();
        let error = required_env(&f, Some(&inside)).unwrap_err();
        assert!(error.contains("inside the repository"), "{error}");

        let big = write_grant(
            &f,
            &" ".repeat(usize::try_from(MAX_GRANT_BYTES).unwrap() + 1),
        );
        assert!(required_env(&f, Some(&big))
            .unwrap_err()
            .contains("cannot read grant"));
    }

    #[cfg(unix)]
    #[test]
    fn grant_behind_a_link_refuses() {
        let f = fixture(None);
        let real = write_grant(&f, &grant_json(&f.head, NOW + 60));
        let link = f.grants.path().join("link.json");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let error = required_env(&f, Some(&link)).unwrap_err();
        assert!(error.contains("cannot read grant"), "{error}");
    }

    // (c) Required with a valid, unexpired grant.
    #[test]
    fn valid_grant_admits() {
        let f = fixture(None);
        let grant = write_grant(&f, &grant_json(&f.head, NOW + 600));
        let admitted = required_env(&f, Some(&grant)).unwrap().unwrap();
        assert_eq!(admitted.commit, f.head);
        assert_eq!(admitted.expires_in, 600);
        assert!(admitted.to_string().contains("expires in 600s"));

        let f = fixture(Some("[testing]\nrequire_gate_grant = true\n"));
        let grant = write_grant(
            &f,
            &grant_json(&f.head.to_uppercase(), NOW + MAX_LIFETIME_SECS),
        );
        let file = grant.as_os_str().to_owned();
        assert!(check(&f, "full", &[(GRANT_FILE_ENV, &file)])
            .unwrap()
            .is_some());
    }

    #[test]
    fn unreadable_requirement_refuses() {
        let f = fixture(None);
        let maybe = OsString::from("yes");
        let error = check(&f, "full", &[(REQUIRE_ENV, &maybe)]).unwrap_err();
        assert!(error.contains("must be 1, true, 0 or false"), "{error}");

        for text in [
            "[testing\n",
            "testing = 1\n",
            "[testing]\nrequire_gate_grant = \"yes\"\n",
        ] {
            let f = fixture(Some(text));
            let error = check(&f, "full", &[]).unwrap_err();
            assert!(
                error.contains("gate grant check refused"),
                "{text}: {error}"
            );
        }
    }

    // Both sources are validated: a malformed project setting refuses even
    // when the environment requires a grant and a valid grant is named, and
    // an unreadable environment value refuses even when the project
    // requires a grant.
    #[test]
    fn each_source_is_validated_when_the_other_requires() {
        let on = OsString::from("1");
        for text in [
            "[testing\n",
            "testing = 1\n",
            "[testing]\nrequire_gate_grant = \"yes\"\n",
        ] {
            let f = fixture(Some(text));
            let grant = write_grant(&f, &grant_json(&f.head, NOW + 600));
            let file = grant.as_os_str().to_owned();
            let error =
                check(&f, "full", &[(REQUIRE_ENV, &on), (GRANT_FILE_ENV, &file)]).unwrap_err();
            assert!(
                error.contains("gate grant check refused"),
                "{text}: {error}"
            );
        }

        let f = fixture(Some("[testing]\nrequire_gate_grant = true\n"));
        let grant = write_grant(&f, &grant_json(&f.head, NOW + 600));
        let file = grant.as_os_str().to_owned();
        let maybe = OsString::from("yes");
        let error = check(
            &f,
            "full",
            &[(REQUIRE_ENV, &maybe), (GRANT_FILE_ENV, &file)],
        )
        .unwrap_err();
        assert!(error.contains("must be 1, true, 0 or false"), "{error}");
    }
}
