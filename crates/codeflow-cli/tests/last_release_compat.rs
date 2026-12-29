//! A minor or patch release refuses nothing that the last release let pass
//! in a project that keeps its settings (TSK-1859 AC-14).
//!
//! `fixtures/last-release/cases.json` holds a project with the policy file
//! the last release shipped, and one case per point: files, Git steps and
//! `codeflow` steps. Each `codeflow` step must end with 0 in this build.
//!
//! The same cases run through the last release itself where
//! `CODEFLOW_LAST_RELEASE_BIN` names its program, so a case that release
//! refused as well is not taken for a proof. Without the variable that half
//! says `not run`; the suite never builds or downloads the program. Every
//! release runs both halves (docs/releasing.md):
//!
//! ```sh
//! CODEFLOW_LAST_RELEASE_BIN=<path of the released codeflow> \
//!   cargo test -p codeflow-cli --test last_release_compat -- --nocapture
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

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/last-release/cases.json")).expect("cases.json")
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
        let values = [("root", shown(&root)), ("home", shown(&home))]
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
            if ["CLAUDE", "CODEX", "GROK", "CODEFLOW"]
                .iter()
                .any(|own| shown.starts_with(own))
            {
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

    /// One `codeflow` step; its output when it did not end with 0.
    fn codeflow(&self, program: &OsStr, step: &Value) -> Result<(), String> {
        let args = self.all(&step["codeflow"]);
        let mut command = self.command(program);
        for (name, value) in step["env"].as_object().into_iter().flatten() {
            command.env(name, self.filled(value.as_str().unwrap()));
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
        if out.status.success() {
            return Ok(());
        }
        Err(format!(
            "codeflow {}: {}\n{}{}",
            args.join(" "),
            out.status,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ))
    }
}

/// Run one case; every `codeflow` step that did not end with 0.
fn run_case(program: &OsStr, fixture: &Value, case: &Value) -> Vec<String> {
    let mut project = Project::new(fixture, case);
    let (mut refused, mut ran) = (Vec::new(), 0);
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
            refused.extend(project.codeflow(program, step).err());
        }
    }
    assert!(ran > 0, "{} runs no codeflow step", case["name"]);
    refused
}

/// Every case through `program`; all refusals are shown at once.
fn check(program: &OsStr) {
    let fixture = fixture();
    let cases = fixture["cases"].as_array().unwrap();
    assert!(!cases.is_empty());
    let mut refusals = Vec::new();
    for case in cases {
        let name = case["name"].as_str().unwrap();
        if case["only"]
            .as_str()
            .is_some_and(|os| os != std::env::consts::OS)
        {
            println!("not run on {}: {name}", std::env::consts::OS);
            continue;
        }
        for refusal in run_case(program, &fixture, case) {
            refusals.push(format!("== {name}\n{refusal}"));
        }
    }
    assert!(
        refusals.is_empty(),
        "{} refused:\n{}",
        refusals.len(),
        refusals.join("\n")
    );
}

#[test]
fn this_build_refuses_nothing_the_last_release_let_pass() {
    check(OsStr::new(env!("CARGO_BIN_EXE_codeflow")));
}

#[test]
fn the_last_release_lets_every_case_pass() {
    let Some(program) = std::env::var_os(LAST_RELEASE) else {
        println!("not run: {LAST_RELEASE} names no program of the last release");
        return;
    };
    let out = Command::new(&program).arg("--version").output().unwrap();
    let version = String::from_utf8_lossy(&out.stdout).to_string();
    let release = fixture()["release"].as_str().unwrap().to_string();
    assert!(
        version.split_whitespace().any(|word| word == release),
        "{LAST_RELEASE} is not {release}: {version}"
    );
    check(&program);
}
