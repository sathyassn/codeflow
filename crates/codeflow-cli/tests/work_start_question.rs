//! `work start --no-fetch --json` (TSK-1796): the read-only answer another
//! program asks before it starts a task. Each test runs the real binary in a
//! real repository and reads the one `work-start/v1` document on stdout.

#[cfg(unix)]
#[allow(dead_code)]
#[path = "support/drain_pipe.rs"]
mod drain_pipe;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

fn git_env(root: &Path, args: &[&str], env: &[(&str, &str)]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(root)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .envs(env.iter().copied())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().into()
}

fn git(root: &Path, args: &[&str]) -> String {
    git_env(root, args, &[])
}

fn write(root: &Path, path: &str, content: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

fn record(id: &str, deps: &str, target: &str) -> String {
    format!("---\nid: {id}\nepic_id: null\nstandalone_reason: bounded outcome\nintegration_target: {target}\ntitle: work {id}\nstatus: todo\nwork_type: feat\nspecs: []\ndepends_on: {deps}\ncreated: 2026-12-27\n---\n\n## Description\nWork.\n\n## Acceptance Criteria\n- AC-1 When run, the command shall succeed. (journey)\n")
}

/// A parent folder holding the repository `repo` on `branch`, with TSK-001
/// ready and TSK-002 waiting on it, both targeting `target`.
struct Fixture {
    parent: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        Self::on("main", "main")
    }

    fn on(branch: &str, target: &str) -> Self {
        Self::configured(branch, target, &[])
    }

    /// [`Fixture::on`] with these settings made before the first commit.
    fn configured(branch: &str, target: &str, settings: &[(&str, &str)]) -> Self {
        let parent = tempfile::tempdir().unwrap();
        let root = parent.path().join("repo");
        std::fs::create_dir(&root).unwrap();
        git(&root, &["init", "-q", "-b", branch]);
        git(&root, &["config", "user.name", "t"]);
        git(&root, &["config", "user.email", "t@example.test"]);
        git(&root, &["config", "core.autocrlf", "false"]);
        for (key, value) in settings {
            git(&root, &["config", key, value]);
        }
        write(
            &root,
            ".codeflow/policy.json",
            "{\n  \"schema_version\": 1,\n  \"git\": {\"work_planning\": \"block\"}\n}\n",
        );
        write(
            &root,
            "project-management/tasks/TSK-001.md",
            &record("TSK-001", "[]", target),
        );
        write(
            &root,
            "project-management/tasks/TSK-002.md",
            &record("TSK-002", "[TSK-001]", target),
        );
        git(&root, &["add", "."]);
        git(&root, &["commit", "-qm", "docs: plan tasks"]);
        Self { parent }
    }

    fn root(&self) -> PathBuf {
        self.parent.path().join("repo")
    }

    /// A bare `origin.git` beside the repository, added as `origin` and
    /// fetched, so `origin/main` and `FETCH_HEAD` are there.
    fn add_origin(&self) {
        let root = self.root();
        let origin = self.parent.path().join("origin.git");
        codeflow_fixture::clone(self.parent.path(), &root, &origin)
            .bare()
            .run();
        git(
            &root,
            &["remote", "add", "origin", origin.to_str().unwrap()],
        );
        git(&root, &["fetch", "-q", "origin"]);
    }

    /// A linked worktree `name` on a new branch `branch` from `from`.
    fn worktree(&self, name: &str, branch: &str, from: &str) -> PathBuf {
        let folder = self.parent.path().join(name);
        git(
            &self.root(),
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                branch,
                folder.to_str().unwrap(),
                from,
            ],
        );
        folder
    }
}

fn cli(dir: &Path, args: &[&str]) -> Output {
    let binary = std::env::var_os("CODEFLOW_TEST_BINARY")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_codeflow").into());
    Command::new(binary)
        .current_dir(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .output()
        .unwrap()
}

/// The one document on stdout, checked for its schema and its exit code.
fn document(out: &Output) -> Value {
    let mut docs = serde_json::Deserializer::from_slice(&out.stdout).into_iter::<Value>();
    let doc = docs
        .next()
        .expect("a document on stdout")
        .unwrap_or_else(|error| {
            panic!(
                "stdout is not JSON ({error}): {}",
                String::from_utf8_lossy(&out.stdout)
            )
        });
    assert!(docs.next().is_none(), "more than one document on stdout");
    assert_eq!(doc["schema"], "work-start/v1");
    assert_eq!(
        doc["exit_code"].as_i64(),
        out.status.code().map(i64::from),
        "{doc}"
    );
    doc
}

fn ask(dir: &Path, task: &str) -> (Value, i32) {
    let out = cli(dir, &["work", "start", task, "--no-fetch", "--json"]);
    let doc = document(&out);
    (doc, out.status.code().unwrap())
}

fn answer(doc: &Value, question: &str) -> (String, String) {
    let q = &doc["questions"][question];
    (
        q["answer"].as_str().unwrap_or_default().to_string(),
        q["code"].as_str().unwrap_or_default().to_string(),
    )
}

fn yes(doc: &Value, question: &str) {
    assert_eq!(answer(doc, question).0, "yes", "{question}: {doc:#}");
}

#[test]
fn a_ready_task_answers_yes_to_all_three_questions() {
    let fx = Fixture::new();
    let wt = fx.worktree("wt", "task/TSK-001-work", "main");
    let (doc, code) = ask(&wt, "TSK-001");
    assert_eq!(code, 0, "{doc:#}");
    assert_eq!(doc["ok"], true);
    assert_eq!(doc["verdict"], "ready");
    for q in ["delivery", "place", "proof"] {
        yes(&doc, q);
    }
    assert_eq!(doc["branch"], "task/TSK-001-work");
    assert_eq!(doc["target_branch"], "main");
    assert_eq!(doc["way_to_main"], "pull_request");
    assert_eq!(doc["merge_role"], "operator");
    assert_eq!(doc["fetched"], false);
    assert_eq!(doc["wrote"], false);
    assert_eq!(doc["folder"]["main_folder"], false);
    assert_eq!(doc["folder"]["clean"], true);
    assert_eq!(doc["main"]["known"], true);
    assert_eq!(doc["main"]["age_basis"], "reflog");
    assert_eq!(doc["task"]["status"], "todo");
    assert_eq!(doc["task"]["criteria"], 1);

    // The text form answers the same, read only.
    let text = cli(&wt, &["work", "start", "TSK-001", "--no-fetch"]);
    assert_eq!(text.status.code(), Some(0));
    let stdout = String::from_utf8(text.stdout).unwrap();
    assert!(
        stdout.contains("work start: TSK-001 ready (read only"),
        "{stdout}"
    );
    assert!(stdout.contains("delivery: yes"), "{stdout}");
}

#[test]
fn open_predecessors_refuse_delivery_and_name_them() {
    let fx = Fixture::new();
    let wt = fx.worktree("wt", "task/TSK-002-work", "main");
    let (doc, code) = ask(&wt, "TSK-002");
    assert_eq!(code, 1, "{doc:#}");
    assert_eq!(doc["ok"], false);
    assert_eq!(
        answer(&doc, "delivery"),
        ("no".into(), "predecessors_open".into())
    );
    yes(&doc, "place");
    let predecessors = doc["task"]["predecessors"].as_array().unwrap();
    assert_eq!(predecessors.len(), 1, "{doc:#}");
    assert_eq!(predecessors[0]["id"], "TSK-001");
    assert_eq!(predecessors[0]["status"], "todo");
    assert_eq!(predecessors[0]["complete"], false);
    assert!(doc["questions"]["delivery"]["next"].is_string(), "{doc:#}");
}

#[test]
fn a_task_that_does_not_exist_is_refused() {
    let fx = Fixture::new();
    let wt = fx.worktree("wt", "task/TSK-099-ghost", "main");
    let (doc, code) = ask(&wt, "TSK-099");
    assert_eq!(code, 1, "{doc:#}");
    assert_eq!(
        answer(&doc, "delivery"),
        ("no".into(), "task_missing".into())
    );
    assert_eq!(doc["task"]["found"], false);
}

#[test]
fn the_folder_of_another_task_is_the_wrong_folder() {
    let fx = Fixture::new();
    let wt = fx.worktree("wt", "task/TSK-002-work", "main");
    let (doc, code) = ask(&wt, "TSK-001");
    assert_eq!(code, 1, "{doc:#}");
    assert_eq!(answer(&doc, "place"), ("no".into(), "wrong_branch".into()));
    assert_eq!(doc["branch"], "task/TSK-002-work");
    // The records are judged on their own: TSK-001 may start.
    yes(&doc, "delivery");
}

#[test]
fn the_main_folder_is_refused_even_on_the_task_branch() {
    let fx = Fixture::new();
    let root = fx.root();
    git(&root, &["switch", "-qc", "task/TSK-001-work"]);
    let (doc, code) = ask(&root, "TSK-001");
    assert_eq!(code, 1, "{doc:#}");
    assert_eq!(answer(&doc, "place"), ("no".into(), "main_folder".into()));
    assert_eq!(doc["folder"]["main_folder"], true);
    yes(&doc, "delivery");
}

#[test]
fn a_dirty_folder_is_refused() {
    let fx = Fixture::new();
    let wt = fx.worktree("wt", "task/TSK-001-work", "main");
    write(&wt, "scratch.txt", "unsaved\n");
    let (doc, code) = ask(&wt, "TSK-001");
    assert_eq!(code, 1, "{doc:#}");
    assert_eq!(answer(&doc, "place"), ("no".into(), "folder_dirty".into()));
    assert_eq!(doc["folder"]["changes"], 1);
    assert_eq!(doc["folder"]["clean"], false);
}

/// A submodule with untracked files, then one with a new commit, makes the
/// work folder not clean; a checked-out submodule without changes does not.
#[test]
fn a_changed_submodule_makes_the_folder_dirty() {
    let fx = Fixture::new();
    let root = fx.root();
    let source = fx.parent.path().join("source");
    std::fs::create_dir(&source).unwrap();
    git(&source, &["init", "-q", "-b", "main"]);
    write(&source, "a.txt", "a\n");
    git(&source, &["add", "."]);
    git(
        &source,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.test",
            "commit",
            "-qm",
            "init",
        ],
    );
    let file = ["-c", "protocol.file.allow=always"];
    git(
        &root,
        &[
            file[0],
            file[1],
            "submodule",
            "add",
            "-q",
            source.to_str().unwrap(),
            "sub",
        ],
    );
    git(&root, &["commit", "-qm", "build: add a submodule"]);
    let wt = fx.worktree("wt", "task/TSK-001-work", "main");
    git(
        &wt,
        &[file[0], file[1], "submodule", "update", "--init", "-q"],
    );
    let (doc, code) = ask(&wt, "TSK-001");
    assert_eq!(code, 0, "a clean submodule: {doc:#}");
    assert_eq!(doc["folder"]["clean"], true);

    write(&wt, "sub/untracked.txt", "x\n");
    let (doc, code) = ask(&wt, "TSK-001");
    assert_eq!(code, 1, "untracked file in a submodule: {doc:#}");
    assert_eq!(answer(&doc, "place"), ("no".into(), "folder_dirty".into()));
    assert_eq!(doc["folder"]["clean"], false);

    std::fs::remove_file(wt.join("sub/untracked.txt")).unwrap();
    write(&wt, "sub/a.txt", "b\n");
    let sub = wt.join("sub");
    git(
        &sub,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.test",
            "commit",
            "-qam",
            "new",
        ],
    );
    let (doc, code) = ask(&wt, "TSK-001");
    assert_eq!(code, 1, "new commit in a submodule: {doc:#}");
    assert_eq!(answer(&doc, "place"), ("no".into(), "folder_dirty".into()));
}

#[test]
fn a_branch_without_a_way_to_main_is_refused() {
    let fx = Fixture::on("main", "develop");
    let root = fx.root();
    git(&root, &["branch", "develop"]);
    let wt = fx.worktree("wt", "task/TSK-001-work", "develop");
    let (doc, code) = ask(&wt, "TSK-001");
    assert_eq!(code, 1, "{doc:#}");
    assert_eq!(
        answer(&doc, "proof"),
        ("no".into(), "no_way_to_main".into())
    );
    assert_eq!(doc["target_branch"], "develop");
    assert!(doc["merge_role"].is_null(), "{doc:#}");
}

#[test]
fn an_old_copy_of_main_reports_its_age() {
    let fx = Fixture::new();
    let root = fx.root();
    write(&root, "notes.txt", "old\n");
    git(&root, &["add", "."]);
    let old = "2020-01-01T00:00:00+0000";
    git_env(
        &root,
        &["commit", "-qm", "docs: an old change"],
        &[("GIT_COMMITTER_DATE", old), ("GIT_AUTHOR_DATE", old)],
    );
    let wt = fx.worktree("wt", "task/TSK-001-work", "main");
    let (doc, code) = ask(&wt, "TSK-001");
    // CodeFlow reports the age; the caller holds the age limit.
    assert_eq!(code, 0, "{doc:#}");
    assert_eq!(doc["main"]["age_basis"], "reflog");
    assert!(
        doc["main"]["updated_at"]
            .as_str()
            .is_some_and(|at| at.starts_with("2020-01-01")),
        "{doc:#}"
    );
    assert!(
        doc["main"]["age_seconds"].as_u64().unwrap() > 5 * 365 * 86_400,
        "{doc:#}"
    );
}

/// A fetch from `origin` that names `main` at the commit held now dates the
/// copy by the time of the `FETCH_HEAD` file, and says so.
#[test]
fn a_fetch_from_the_remote_dates_the_copy_by_the_file_time() {
    let fx = Fixture::new();
    fx.add_origin();
    let wt = fx.worktree("wt", "task/TSK-001-work", "origin/main");
    let (doc, _) = ask(&wt, "TSK-001");
    assert_eq!(doc["main"]["name"], "origin/main", "{doc:#}");
    assert_eq!(doc["main"]["remote"], "origin");
    assert_eq!(doc["main"]["age_basis"], "last_fetch", "{doc:#}");
    assert_eq!(doc["main"]["age_measured_from"], "fetch_head_file_time");
    assert!(doc["main"]["age_problem"].is_null());
}

/// Rows of a second remote appended to `FETCH_HEAD` leave the age unknown
/// with a reason: the file time is no longer the time of this fetch.
#[test]
fn rows_of_two_remotes_leave_the_age_unknown() {
    let fx = Fixture::new();
    fx.add_origin();
    let root = fx.root();
    let sha = git(&root, &["rev-parse", "origin/main"]);
    let fetch_head = root.join(".git/FETCH_HEAD");
    let mut text = std::fs::read_to_string(&fetch_head).unwrap();
    writeln!(text, "{sha}\t\tbranch 'main' of /elsewhere/other").unwrap();
    std::fs::write(&fetch_head, text).unwrap();
    let wt = fx.worktree("wt", "task/TSK-001-work", "origin/main");
    let (doc, _) = ask(&wt, "TSK-001");
    assert!(doc["main"]["age_seconds"].is_null(), "{doc:#}");
    assert!(doc["main"]["age_basis"].is_null(), "{doc:#}");
    assert!(
        doc["main"]["age_problem"]
            .as_str()
            .is_some_and(|why| why.contains("more than one remote")),
        "{doc:#}"
    );
}

/// A row of an identically named branch from another remote does not date
/// the copy; the reflog does.
#[test]
fn a_branch_of_the_same_name_from_another_remote_does_not_count() {
    let fx = Fixture::new();
    fx.add_origin();
    let root = fx.root();
    let sha = git(&root, &["rev-parse", "origin/main"]);
    std::fs::write(
        root.join(".git/FETCH_HEAD"),
        format!("{sha}\t\tbranch 'main' of /elsewhere/other\n"),
    )
    .unwrap();
    let wt = fx.worktree("wt", "task/TSK-001-work", "origin/main");
    let (doc, _) = ask(&wt, "TSK-001");
    assert_eq!(doc["main"]["last_fetch_named_it"], false, "{doc:#}");
    assert_eq!(doc["main"]["age_basis"], "reflog", "{doc:#}");
    assert_eq!(doc["main"]["age_measured_from"], "reflog_entry_time");
}

#[test]
fn a_missing_copy_of_main_leaves_proof_unknown() {
    let fx = Fixture::on("trunk", "trunk");
    let wt = fx.worktree("wt", "task/TSK-001-work", "trunk");
    let (doc, code) = ask(&wt, "TSK-001");
    assert_eq!(code, 3, "{doc:#}");
    assert_eq!(doc["verdict"], "unknown");
    assert_eq!(
        answer(&doc, "proof"),
        ("unknown".into(), "main_unknown".into())
    );
    assert_eq!(doc["main"]["known"], false);
    yes(&doc, "delivery");
    yes(&doc, "place");
}

#[test]
fn a_damaged_record_refuses_delivery() {
    let fx = Fixture::new();
    let root = fx.root();
    write(
        &root,
        "project-management/tasks/TSK-003.md",
        "---\nid: TSK-003\nstatus: [\n---\n\nbroken\n",
    );
    git(&root, &["add", "."]);
    git(&root, &["commit", "-qm", "docs: a damaged record"]);
    let wt = fx.worktree("wt", "task/TSK-001-work", "main");
    let (doc, code) = ask(&wt, "TSK-001");
    assert_eq!(code, 1, "{doc:#}");
    assert_eq!(
        answer(&doc, "delivery"),
        ("no".into(), "records_invalid".into())
    );
    assert_eq!(
        doc["questions"]["delivery"]["next"],
        "codeflow validate --docs"
    );
}

#[test]
fn no_repository_at_all_is_answered_in_json() {
    let dir = tempfile::tempdir().unwrap();
    let (doc, code) = ask(dir.path(), "TSK-001");
    assert_eq!(code, 1, "{doc:#}");
    assert_eq!(answer(&doc, "place"), ("no".into(), "no_repository".into()));
    assert_eq!(doc["folder"]["repository"], false);
    assert_eq!(answer(&doc, "delivery").0, "unknown");
}

/// `--json` without `--no-fetch` in a clone with no remote: nothing is
/// fetched and nothing written, and the document says so.
#[test]
fn json_without_a_remote_reports_no_fetch_and_no_write() {
    let fx = Fixture::new();
    let wt = fx.worktree("wt", "task/TSK-001-work", "main");
    let out = cli(&wt, &["work", "start", "TSK-001", "--json"]);
    let doc = document(&out);
    assert_eq!(doc["fetched"], false, "{doc:#}");
    assert_eq!(doc["wrote"], false, "{doc:#}");
}

/// `--json` without `--no-fetch` with an `origin`: the fetch runs and
/// writes, and the document says so.
#[test]
fn json_with_a_fetch_reports_the_fetch_and_the_write() {
    let fx = Fixture::new();
    fx.add_origin();
    let wt = fx.worktree("wt", "task/TSK-001-work", "origin/main");
    let out = cli(&wt, &["work", "start", "TSK-001", "--json"]);
    let doc = document(&out);
    assert_eq!(doc["fetched"], true, "{doc:#}");
    assert_eq!(doc["wrote"], true, "{doc:#}");
}

/// Run `work start TSK-001 --no-fetch --json` in `dir`, killed and failed
/// when it takes longer than `seconds`.
#[cfg(unix)]
fn ask_within(dir: &Path, seconds: u64) -> Output {
    use std::process::Stdio;
    let binary = std::env::var_os("CODEFLOW_TEST_BINARY")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_codeflow").into());
    let mut child = Command::new(binary)
        .current_dir(dir)
        .args(["work", "start", "TSK-001", "--no-fetch", "--json"])
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = drain_pipe::drain_pipe(child.stdout.take());
    let stderr = drain_pipe::drain_pipe(child.stderr.take());
    let started = std::time::Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if started.elapsed() > std::time::Duration::from_secs(seconds) {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("work start did not finish within {seconds} seconds");
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    Output {
        status,
        stdout: stdout.join().unwrap(),
        stderr: stderr.join().unwrap(),
    }
}

#[cfg(unix)]
fn mkfifo(path: &Path) {
    let made = Command::new("mkfifo").arg(path).status().unwrap();
    assert!(made.success(), "mkfifo {}", path.display());
}

/// `FETCH_HEAD` is a named pipe: it is refused without blocking, and the
/// copy's age is unknown.
#[cfg(unix)]
#[test]
fn a_named_pipe_as_fetch_head_never_blocks() {
    let fx = Fixture::new();
    fx.add_origin();
    let root = fx.root();
    let fetch_head = root.join(".git/FETCH_HEAD");
    std::fs::remove_file(&fetch_head).unwrap();
    mkfifo(&fetch_head);
    let wt = fx.worktree("wt", "task/TSK-001-work", "origin/main");
    let out = ask_within(&wt, 15);
    let doc = document(&out);
    assert_eq!(out.status.code(), Some(3), "{doc:#}");
    assert_eq!(
        answer(&doc, "proof"),
        ("unknown".into(), "copy_unreadable".into()),
        "{doc:#}"
    );
}

/// A named pipe among the records in the working tree: the answer reads the
/// records of the commit (`records_at`), so the pipe is never opened, and
/// the document comes within the time limit with the commit's answer.
#[cfg(unix)]
#[test]
fn a_named_pipe_among_the_records_ends_in_a_document_in_time() {
    let fx = Fixture::new();
    let wt = fx.worktree("wt", "task/TSK-001-work", "main");
    mkfifo(&wt.join("project-management/tasks/TSK-009.md"));
    let out = ask_within(&wt, 40);
    let doc = document(&out);
    assert_eq!(out.status.code(), Some(0), "{doc:#}");
    assert_eq!(doc["ok"], true, "{doc:#}");
    assert_eq!(doc["records_at"], doc["target"]["commit"], "{doc:#}");
    assert!(!doc.to_string().contains("TSK-009"), "{doc:#}");
}

/// `.codeflow/project.toml` is a named pipe: the version check before the
/// question does not read it, and the question's own read is in the time
/// limit, so the document still comes.
#[cfg(unix)]
#[test]
fn a_named_pipe_as_the_project_state_ends_in_a_document() {
    let fx = Fixture::new();
    let wt = fx.worktree("wt", "task/TSK-001-work", "main");
    mkfifo(&wt.join(".codeflow/project.toml"));
    let out = ask_within(&wt, 40);
    let doc = document(&out);
    assert!(matches!(out.status.code(), Some(1..=3)), "{doc:#}");
    assert_eq!(doc["ok"], false, "{doc:#}");
}

/// When the working directory is gone, `codeflow` writes the document
/// and exits with code 2.
#[cfg(unix)]
#[test]
fn a_folder_that_is_gone_is_answered_in_json() {
    let dir = tempfile::tempdir().unwrap();
    let gone = dir.path().join("gone");
    std::fs::create_dir(&gone).unwrap();
    let binary = std::env::var_os("CODEFLOW_TEST_BINARY")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_codeflow").into());
    let out = Command::new("/bin/sh")
        .arg("-c")
        .arg("cd \"$1\" && rmdir \"$1\" && exec \"$2\" work start TSK-001 --no-fetch --json")
        .arg("sh")
        .arg(&gone)
        .arg(&binary)
        .output()
        .unwrap();
    let doc = document(&out);
    assert_eq!(out.status.code(), Some(2), "{doc:#}");
    assert_eq!(doc["verdict"], "error");
    assert_eq!(doc["ok"], false);
}

#[test]
fn on_with_no_fetch_is_a_usage_error_in_json() {
    let fx = Fixture::new();
    let wt = fx.worktree("wt", "task/TSK-001-work", "main");
    let out = cli(
        &wt,
        &[
            "work",
            "start",
            "TSK-001",
            "--no-fetch",
            "--json",
            "--on",
            "TSK-000@0000000000000000000000000000000000000000",
        ],
    );
    let doc = document(&out);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(doc["verdict"], "error");
}

/// Every file and directory under `dir` with its kind, size, modification
/// time and bytes.
type Snapshot = BTreeMap<PathBuf, (String, u64, Option<std::time::SystemTime>, Vec<u8>)>;

fn snapshot(dir: &Path) -> Snapshot {
    let mut seen = Snapshot::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(path) = stack.pop() {
        let meta = std::fs::symlink_metadata(&path).unwrap();
        let kind = meta.file_type();
        let bytes = if kind.is_file() {
            std::fs::read(&path).unwrap()
        } else if kind.is_symlink() {
            std::fs::read_link(&path)
                .unwrap()
                .to_string_lossy()
                .into_owned()
                .into_bytes()
        } else {
            Vec::new()
        };
        if kind.is_dir() {
            for entry in std::fs::read_dir(&path).unwrap() {
                stack.push(entry.unwrap().path());
            }
        }
        seen.insert(
            path.strip_prefix(dir).unwrap().to_path_buf(),
            (format!("{kind:?}"), meta.len(), meta.modified().ok(), bytes),
        );
    }
    seen
}

fn assert_same(before: &Snapshot, after: &Snapshot, what: &str) {
    let changed: Vec<_> = before
        .keys()
        .chain(after.keys())
        .filter(|path| before.get(*path) != after.get(*path))
        .collect();
    assert!(changed.is_empty(), "{what}: changed {changed:?}");
}

/// A repository that keeps no reflogs: the copies have no reflog age, and
/// no reflog or folder for one is created (libgit2 creates a missing reflog
/// when asked to read it).
#[test]
fn a_repository_without_reflogs_gets_none_and_nothing_is_written() {
    let fx = Fixture::configured("main", "main", &[("core.logAllRefUpdates", "false")]);
    let root = fx.root();
    let wt = fx.worktree("wt", "task/TSK-001-work", "main");
    for logs in [root.join(".git/logs"), root.join(".git/worktrees/wt/logs")] {
        if logs.exists() {
            std::fs::remove_dir_all(&logs).unwrap();
        }
    }
    let before = snapshot(fx.parent.path());
    let (doc, code) = ask(&wt, "TSK-001");
    assert_same(
        &before,
        &snapshot(fx.parent.path()),
        "repository without reflogs",
    );
    assert_eq!(code, 0, "{doc:#}");
    assert!(doc["main"]["updated_at"].is_null(), "{doc:#}");
    assert!(doc["main"]["age_basis"].is_null(), "{doc:#}");
    assert!(!root.join(".git/logs").exists());
}

/// An unchanged file whose time differs from the one the index recorded, and
/// equals the time of the index itself: a status read that may refresh the
/// index rewrites it here on every platform, however fine its clock is.
#[test]
fn a_file_with_an_out_of_date_index_time_leaves_the_index_untouched() {
    let fx = Fixture::new();
    let wt = fx.worktree("wt", "task/TSK-001-work", "main");
    let index = fx.root().join(".git/worktrees/wt/index");
    // Two seconds back, so the file differs from its index entry even where
    // the checkout and the index were written in one clock tick.
    let time =
        std::fs::metadata(&index).unwrap().modified().unwrap() - std::time::Duration::from_secs(2);
    for path in [index, wt.join("project-management/tasks/TSK-001.md")] {
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(time)
            .unwrap();
    }
    let before = snapshot(fx.parent.path());
    let (doc, code) = ask(&wt, "TSK-001");
    assert_same(
        &before,
        &snapshot(fx.parent.path()),
        "repository with an out of date index time",
    );
    assert_eq!(code, 0, "{doc:#}");
    yes(&doc, "place");
}

#[test]
fn nothing_under_the_repository_or_home_is_written() {
    let fx = Fixture::new();
    let ready = fx.worktree("ready", "task/TSK-001-work", "main");
    let waiting = fx.worktree("waiting", "task/TSK-002-work", "main");
    let dirty = fx.worktree("dirty", "task/TSK-001-dirty", "main");
    write(&dirty, "scratch.txt", "unsaved\n");
    let home = tempfile::tempdir().unwrap();
    let binary = std::env::var_os("CODEFLOW_TEST_BINARY")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_codeflow").into());
    for (folder, task, expected) in [
        (&ready, "TSK-001", 0),
        (&waiting, "TSK-002", 1),
        (&dirty, "TSK-001", 1),
    ] {
        let before = snapshot(fx.parent.path());
        let home_before = snapshot(home.path());
        let out = Command::new(&binary)
            .current_dir(folder)
            .args(["work", "start", task, "--no-fetch", "--json"])
            .env("HOME", home.path())
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .output()
            .unwrap();
        let doc = document(&out);
        assert_eq!(out.status.code(), Some(expected), "{doc:#}");
        assert_same(
            &before,
            &snapshot(fx.parent.path()),
            "repository and worktrees",
        );
        assert_same(&home_before, &snapshot(home.path()), "home");
    }
}

/// A folder holding a `git` that fails loudly and leaves a mark in `marks`.
#[cfg(unix)]
fn loud_git(marks: &Path) -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt as _;
    let tools = tempfile::tempdir().unwrap();
    let mark = marks.join("git");
    write(
        tools.path(),
        "git",
        &format!(
            "#!/bin/sh\necho \"git ran: $*\" >> '{}'\necho 'fatal: this test forbids git' >&2\nexit 128\n",
            mark.display()
        ),
    );
    std::fs::set_permissions(
        tools.path().join("git"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    tools
}

/// The work branch holds a commit that was cherry-picked onto `main`, and
/// another branch carries the same task: the plain form's landing look runs
/// `git cherry` for such branches, even for the branch in question. With a
/// loud `git` first in PATH the read-only form starts none, and the branch
/// in question is not among the other branches.
#[cfg(unix)]
#[test]
fn the_read_only_form_starts_no_git_for_a_landing_look() {
    let fx = Fixture::new();
    let root = fx.root();
    // Claim TSK-001 so its recorded base remains valid once main advances
    // via the cherry-pick, and use distinct commit timestamps so the
    // cherry-pick deterministically produces a different commit OID.
    let claimed = cli(&root, &["work", "claim", "TSK-001"]);
    assert!(
        claimed.status.success(),
        "work claim failed: {}",
        String::from_utf8_lossy(&claimed.stderr)
    );
    let branch = git(
        &root,
        &[
            "branch",
            "--list",
            "task/TSK-001-*",
            "--format=%(refname:short)",
        ],
    );
    assert!(
        !branch.is_empty() && !branch.contains('\n'),
        "claimed branch: {branch:?}"
    );
    let wt = fx.parent.path().join("wt");
    git(
        &root,
        &["worktree", "add", "-q", wt.to_str().unwrap(), &branch],
    );
    write(&wt, "notes.txt", "work\n");
    git(&wt, &["add", "."]);
    git_env(
        &wt,
        &["commit", "-qm", "feat: work"],
        &[
            ("GIT_AUTHOR_DATE", "2026-12-27T00:00:00+0000"),
            ("GIT_COMMITTER_DATE", "2026-12-27T00:00:00+0000"),
        ],
    );
    let picked = git(&wt, &["rev-parse", "HEAD"]);
    git_env(
        &root,
        &["cherry-pick", &picked],
        &[("GIT_COMMITTER_DATE", "2026-12-27T00:00:01+0000")],
    );
    assert_ne!(
        git(&root, &["rev-parse", "main"]),
        picked,
        "cherry-pick creates a distinct commit on main"
    );
    git(&root, &["branch", "task/TSK-001-other", &picked]);
    let marks = tempfile::tempdir().unwrap();
    let tools = loud_git(marks.path());
    let binary = std::env::var_os("CODEFLOW_TEST_BINARY")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_codeflow").into());
    let path = std::env::join_paths(std::iter::once(tools.path().to_path_buf()).chain(
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
    ))
    .unwrap();
    let out = Command::new(binary)
        .current_dir(&wt)
        .args(["work", "start", "TSK-001", "--no-fetch", "--json"])
        .env("PATH", path)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .output()
        .unwrap();
    let doc = document(&out);
    let ran = std::fs::read_to_string(marks.path().join("git")).unwrap_or_default();
    assert!(ran.is_empty(), "git ran:\n{ran}");
    let others: Vec<_> = doc["other_branches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b.as_str().unwrap().to_string())
        .collect();
    assert!(!others.iter().any(|b| b == branch.as_str()), "{doc:#}");
    assert!(others.iter().any(|b| b == "task/TSK-001-other"), "{doc:#}");
    yes(&doc, "place");
}

/// A cleared environment as Agent Fleet sets it (no `HOME`, Git given no
/// protocol), with Git pointed at another repository, Git configuration
/// that would run programs, and stand-ins for `git`, `gh` and `ssh` that
/// leave a mark when run: the answer is the same, nothing runs and the
/// other repository is untouched.
#[cfg(unix)]
#[test]
fn a_hostile_environment_changes_nothing_and_runs_nothing() {
    use std::os::unix::fs::PermissionsExt as _;
    let fx = Fixture::new();
    let wt = fx.worktree("wt", "task/TSK-001-work", "main");
    let other = Fixture::new();
    let tools = tempfile::tempdir().unwrap();
    let marks = tempfile::tempdir().unwrap();
    // Holds the hostile configuration; never given as HOME.
    let home = tempfile::tempdir().unwrap();
    for tool in ["git", "gh", "ssh"] {
        let mark = marks.path().join(tool);
        write(
            tools.path(),
            tool,
            &format!("#!/bin/sh\n: > '{}'\nexit 1\n", mark.display()),
        );
        std::fs::set_permissions(
            tools.path().join(tool),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
    }
    let ran = marks.path().join("config-ran");
    let config = home.path().join(".gitconfig");
    write(
        home.path(),
        ".gitconfig",
        &format!(
            "[core]\n\tfsmonitor = touch '{0}'\n\tsshCommand = touch '{0}'\n[diff]\n\texternal = touch '{0}'\n",
            ran.display()
        ),
    );
    let other_before = snapshot(other.parent.path());
    let before = snapshot(fx.parent.path());
    let binary = std::env::var_os("CODEFLOW_TEST_BINARY")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_codeflow").into());
    // A binary built for coverage writes its profile where
    // LLVM_PROFILE_FILE says, else into the current folder, which is the
    // asked repository. The cleared environment keeps the run's own profile
    // path, or a folder outside both repositories, so the snapshots below
    // still see every other change. The variable steers no git or tool.
    let profiles = tempfile::tempdir().unwrap();
    // A relative path would land in the asked repository again.
    let profile = std::env::var_os("LLVM_PROFILE_FILE")
        .filter(|path| Path::new(path).is_absolute())
        .unwrap_or_else(|| {
            profiles
                .path()
                .join("codeflow-%p-%m.profraw")
                .into_os_string()
        });
    let out = Command::new(binary)
        .current_dir(&wt)
        .args(["work", "start", "TSK-001", "--no-fetch", "--json"])
        .env_clear()
        .env("LLVM_PROFILE_FILE", profile)
        .env("PATH", tools.path())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .env("NO_COLOR", "1")
        .env("GIT_ALLOW_PROTOCOL", "none")
        .env("GIT_DIR", other.root().join(".git"))
        .env("GIT_WORK_TREE", other.root())
        .env("GIT_INDEX_FILE", other.root().join(".git/index"))
        .env("GIT_CONFIG_GLOBAL", &config)
        .env(
            "GIT_CONFIG_PARAMETERS",
            format!("'core.fsmonitor=touch {}'", ran.display()),
        )
        .env("GIT_SSH_COMMAND", format!("touch {}", ran.display()))
        .env("GIT_EXTERNAL_DIFF", format!("touch {}", ran.display()))
        .output()
        .unwrap();
    let doc = document(&out);
    assert_eq!(out.status.code(), Some(0), "{doc:#}");
    assert_eq!(doc["branch"], "task/TSK-001-work");
    for q in ["delivery", "place", "proof"] {
        yes(&doc, q);
    }
    let marked: Vec<_> = std::fs::read_dir(marks.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert!(marked.is_empty(), "a program ran: {marked:?}");
    assert_same(&before, &snapshot(fx.parent.path()), "the asked repository");
    assert_same(
        &other_before,
        &snapshot(other.parent.path()),
        "the other repository",
    );
}
