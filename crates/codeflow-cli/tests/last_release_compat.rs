//! A minor or patch release refuses nothing that the last release let pass
//! in a project that keeps its settings, and lets nothing pass that the last
//! release refused, unless a task decided it (TSK-1859 AC-14).
//!
//! `fixtures/last-release/cases.json` holds a project with the policy file
//! the last release shipped, and one case per point: files, Git steps and
//! `codeflow` steps. A `codeflow` step ends with 0, and `warns` is in what
//! this build prints. A `refused` step fails in both releases and names that
//! text. A `milder` step failed in the last release and only warns here; it
//! names the task that decided so.
//!
//! The same cases run through the last release itself, so a case that release
//! judged otherwise is not taken for a proof. That half needs
//! `CODEFLOW_LAST_RELEASE_BIN`, the path of its program; the suite never
//! builds or downloads one. A developer's run shows it as ignored. The
//! release test asks for it, and then it fails without the program
//! (docs/releasing.md):
//!
//! ```sh
//! CODEFLOW_LAST_RELEASE_BIN=<path of the released codeflow> \
//!   cargo test -p codeflow-cli --test last_release_compat -- --include-ignored
//! ```

#![cfg(unix)]

use serde_json::Value;
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[path = "support/git_isolation.rs"]
mod git_isolation;

const LAST_RELEASE: &str = "CODEFLOW_LAST_RELEASE_BIN";

/// Harness environment prefixes stripped from test child processes.
/// None is a Git variable prefix.
const HARNESS_PREFIXES: [&str; 4] = ["CLAUDE", "CODEX", "GROK", "CODEFLOW"];

/// Whether `name` is an inherited harness variable to strip from a child
/// process; matches only [`HARNESS_PREFIXES`] and never any Git variable.
fn is_harness_var(name: &str) -> bool {
    !matches!(name.as_bytes(), [b'G', b'I', b'T', b'_', ..])
        && HARNESS_PREFIXES.iter().any(|own| name.starts_with(own))
}

#[test]
fn harness_prefix_filter_never_matches_git_variables() {
    let git_prefix: String = ['G', 'I', 'T', '_'].into_iter().collect();
    for prefix in HARNESS_PREFIXES {
        assert!(!prefix.starts_with(&git_prefix));
        assert!(is_harness_var(&format!("{prefix}_SESSION")));
    }
    for suffix in [
        "CONFIG",
        "CONFIG_COUNT",
        "CONFIG_PARAMETERS",
        "DIR",
        "WORK_TREE",
    ] {
        let name = format!("{git_prefix}{suffix}");
        assert!(!is_harness_var(&name), "{name} must not be stripped");
    }
    for git_var in ["GIT_CONFIG_GLOBAL", "GIT_CONFIG_SYSTEM", "GIT_DIR"] {
        assert!(!is_harness_var(git_var), "{git_var} must not be stripped");
    }
}

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/last-release/cases.json")).expect("cases.json")
}

/// Which program runs the cases.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Release {
    This,
    Last,
}

/// One case's folder, with the values its steps may name as `{name}`.
struct Project {
    _temp: tempfile::TempDir,
    root: PathBuf,
    values: BTreeMap<String, String>,
}

impl Project {
    fn new(fixture: &Value, case: &Value) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let (root, home) = (base.join("repo"), base.join("home"));
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&home).unwrap();
        let shown = |path: &Path| path.to_str().unwrap().to_string();
        let values = [
            ("root", shown(&root)),
            ("home", shown(&home)),
            // Never whole in a file: the secret scan would name it here too.
            ("key", format!("AKIA{}", "IOSFODNN7EXAMPLF")),
        ]
        .map(|(name, value)| (name.to_string(), value))
        .into();
        let project = Self {
            _temp: temp,
            root,
            values,
        };
        project.git(&["init", "-q", "-b", "main"]);
        project.git(&["config", "user.name", "t"]);
        project.git(&["config", "user.email", "t@example.test"]);
        for (path, text) in fixture["files"].as_object().unwrap() {
            project.write(OsStr::new(path), text.as_str().unwrap());
        }
        let mut policy = fixture["policy"].clone();
        for (key, level) in case["policy"].as_object().into_iter().flatten() {
            policy["git"][key] = level.clone();
        }
        project.write(OsStr::new(".codeflow/policy.json"), &policy.to_string());
        project.git(&["add", "-A"]);
        project.git(&["commit", "-q", "-m", "chore: plan the work"]);
        project
    }

    fn filled(&self, text: &str) -> String {
        self.values
            .iter()
            .fold(text.to_string(), |text, (name, value)| {
                text.replace(&format!("{{{name}}}"), value)
            })
    }

    fn all(&self, list: &Value) -> Vec<String> {
        list.as_array()
            .unwrap()
            .iter()
            .map(|word| self.filled(word.as_str().unwrap()))
            .collect()
    }

    fn write(&self, path: &OsStr, text: &str) {
        let path = self.root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// A program in the project, away from the settings of whoever runs it.
    fn command(&self, program: &OsStr) -> Command {
        let mut command = Command::new(program);
        git_isolation::strip_host_git_state(&mut command);
        for (name, _) in std::env::vars_os() {
            let shown = name.to_string_lossy();
            if is_harness_var(&shown) {
                command.env_remove(&name);
            }
        }
        command
            .current_dir(&self.root)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .env("HOME", &self.values["home"])
            .env("CODEFLOW_HOME", &self.values["home"]);
        command
    }

    fn git<S: AsRef<OsStr> + std::fmt::Debug>(&self, args: &[S]) -> String {
        let out = self.command(OsStr::new("git")).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    /// One `codeflow` step; what is wrong with its answer, if anything.
    fn codeflow(&self, program: &OsStr, release: Release, step: &Value) -> Result<(), String> {
        let args = self.all(&step["codeflow"]);
        let mut command = self.command(program);
        for (name, value) in step["env"].as_object().into_iter().flatten() {
            match name.as_str() {
                "CLAUDE_PROJECT_DIR" => {
                    command.env("CLAUDE_PROJECT_DIR", self.filled(value.as_str().unwrap()));
                }
                other => {
                    panic!("unsupported step env key in last-release cases.json: {other}");
                }
            }
        }
        let mut child = command
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let input = self.filled(step["stdin"].as_str().unwrap_or_default());
        // A command that does not read its input may have closed it.
        let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
        let out = child.wait_with_output().unwrap();
        let printed = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let refusal = step["refused"].as_str().or_else(|| {
            (release == Release::Last)
                .then(|| step["milder"]["refused"].as_str())
                .flatten()
        });
        let warning = (release == Release::This)
            .then(|| step["warns"].as_str())
            .flatten();
        let (wanted, right) = match (refusal, warning) {
            (Some(text), _) => (
                format!("a refusal with {text:?}"),
                !out.status.success() && printed.contains(text),
            ),
            (None, Some(text)) => (
                format!("exit 0 with {text:?}"),
                out.status.success() && printed.contains(text),
            ),
            (None, None) => ("exit 0".to_string(), out.status.success()),
        };
        if right {
            return Ok(());
        }
        Err(format!(
            "codeflow {}: wanted {wanted}, got {}\n{printed}",
            args.join(" "),
            out.status
        ))
    }
}

/// Run one case; every `codeflow` step with a wrong answer.
fn run_case(program: &OsStr, release: Release, fixture: &Value, case: &Value) -> Vec<String> {
    let mut project = Project::new(fixture, case);
    let (mut wrong, mut ran) = (Vec::new(), 0);
    for step in case["steps"].as_array().unwrap() {
        if let Some(path) = step["write"].as_str() {
            project.write(
                OsStr::new(path),
                &project.filled(step["text"].as_str().unwrap()),
            );
        } else if let Some(name) = step["write_bytes_name"].as_array() {
            let name: Vec<u8> = name
                .iter()
                .map(|byte| u8::try_from(byte.as_u64().unwrap()).unwrap())
                .collect();
            project.write(OsStr::from_bytes(&name), step["text"].as_str().unwrap());
        } else if let Some(folder) = step["remove_dir"].as_str() {
            std::fs::remove_dir_all(project.filled(folder)).unwrap();
        } else if step["git"].is_array() {
            let out = project.git(&project.all(&step["git"]));
            if let Some(name) = step["save"].as_str() {
                project.values.insert(name.to_string(), out);
            }
        } else {
            assert!(step["codeflow"].is_array(), "unknown step: {step}");
            ran += 1;
            wrong.extend(project.codeflow(program, release, step).err());
        }
    }
    assert!(ran > 0, "{} runs no codeflow step", case["name"]);
    wrong
}

/// Every case through `program`; all wrong answers are shown at once.
fn check(program: &OsStr, release: Release) {
    let fixture = fixture();
    let cases = fixture["cases"].as_array().unwrap();
    assert!(!cases.is_empty());
    let mut wrong = Vec::new();
    for case in cases {
        let name = case["name"].as_str().unwrap();
        if case["only"]
            .as_str()
            .is_some_and(|os| os != std::env::consts::OS)
        {
            println!("not run on {}: {name}", std::env::consts::OS);
            continue;
        }
        for answer in run_case(program, release, &fixture, case) {
            wrong.push(format!("== {name}\n{answer}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

#[test]
fn this_build_judges_a_project_of_the_last_release_as_before() {
    check(OsStr::new(env!("CARGO_BIN_EXE_codeflow")), Release::This);
}

#[test]
#[ignore = "needs CODEFLOW_LAST_RELEASE_BIN, the program of the last release"]
fn the_last_release_gives_the_answers_the_cases_name() {
    let program = std::env::var_os(LAST_RELEASE).unwrap_or_else(|| {
        panic!("{LAST_RELEASE} names no program: the comparison with the last release did not run")
    });
    let out = Command::new(&program).arg("--version").output().unwrap();
    let version = String::from_utf8_lossy(&out.stdout).to_string();
    let release = fixture()["release"].as_str().unwrap().to_string();
    assert!(
        version.split_whitespace().any(|word| word == release),
        "{LAST_RELEASE} is not {release}: {version}"
    );
    check(&program, Release::Last);
}
