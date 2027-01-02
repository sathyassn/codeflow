//! `codeflow test` gate guards and progress, driven through the real binary
//! (TSK-134, TSK-094): a start line per target on stderr, heavy runs side by
//! side by host capacity (TSK-1145), and a warning for a cargo target directory outside the
//! worktree.

use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

#[cfg(unix)]
#[path = "test_gate_cli/capacity.rs"]
mod capacity;
#[cfg(unix)]
#[path = "test_gate_cli/containment.rs"]
mod containment;
#[path = "support/drain_pipe.rs"]
mod drain_pipe;
#[path = "test_gate_cli/evidence.rs"]
mod evidence;
#[path = "test_gate_cli/gate_grant.rs"]
mod gate_grant;
#[path = "test_gate_cli/named_config.rs"]
mod named_config;
#[path = "support/own_repository.rs"]
mod own_repository;
#[cfg(unix)]
#[path = "test_gate_cli/reserve_jobs.rs"]
mod reserve_jobs;
#[cfg(unix)]
#[path = "test_gate_cli/reserved_lock.rs"]
mod reserved_lock;
use drain_pipe::{drain_lines, drain_pipe};

fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(args)
        .env("CODEFLOW_HOOK_BINARY", env!("CARGO_BIN_EXE_codeflow"))
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .current_dir(dir)
        .output()
        .expect("git runs");
    assert!(output.status.success(), "git {args:?} failed");
}

/// A temp git repository with `config` as its test config.
fn repo(config: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q", "-b", "main"]);
    git(dir.path(), &["config", "user.name", "Test"]);
    git(dir.path(), &["config", "user.email", "test@example.com"]);
    std::fs::write(dir.path().join("README.md"), "hello\n").unwrap();
    git(dir.path(), &["add", "README.md"]);
    git(dir.path(), &["commit", "-q", "-m", "chore: initial commit"]);
    std::fs::create_dir_all(dir.path().join(".codeflow")).unwrap();
    std::fs::write(dir.path().join(".codeflow/test-config.json"), config).unwrap();
    dir
}

fn command(dir: &Path, home: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(
        std::env::var_os("CODEFLOW_TEST_GATE_BIN")
            .unwrap_or_else(|| env!("CARGO_BIN_EXE_codeflow").into()),
    );
    cmd.args(args)
        .current_dir(dir)
        .env("CODEFLOW_HOME", home)
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("CI")
        // A host that requires gate grants must not refuse these fixture
        // full runs; tests that exercise the grant set these explicitly.
        .env_remove("CODEFLOW_REQUIRE_GATE_GRANT")
        .env_remove("CODEFLOW_GATE_GRANT_FILE");
    cmd
}

fn run(dir: &Path, home: &Path, args: &[&str]) -> Output {
    command(dir, home, args).output().expect("codeflow runs")
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).to_string()
}

/// TSK-1044: quick runs no longer compare with the task line, since no
/// record earns selection credit; each control names why every target runs.
#[test]
fn every_selection_control_names_why_every_target_runs() {
    let dir = repo(
        r#"{"schema_version":"1.0","targets":[{"name":"check","runner":"custom","modes":{"quick":{"command":"echo checked"}}}]}"#,
    );
    let home = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(".gitignore"), "target/\n").unwrap();
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-qm", "test: one check"]);
    for (args, reason) in [
        (
            vec!["test", "--mode", "quick"],
            "every target: no local run record earns selection credit (ADR-0089)",
        ),
        (
            vec!["test", "--mode", "quick", "--since", "HEAD"],
            "every target: --since HEAD narrows nothing",
        ),
        (
            vec!["test", "--mode", "quick", "--all"],
            "--all: every target",
        ),
    ] {
        let output = run(dir.path(), home.path(), &args);
        assert!(output.status.success(), "{}", stderr(&output));
        assert!(stderr(&output).contains(reason), "{}", stderr(&output));
        assert!(
            stderr(&output).contains("starting target 'check'"),
            "{}",
            stderr(&output)
        );
    }
}

/// A target that used more than half its limit is named with its measured
/// time, its limit and the value to set, and the run still passes. A target
/// far below its limit is not named. The slow target leaves seven seconds
/// before its limit, so a busy machine does not turn the sample into a
/// timeout.
#[cfg(unix)]
#[test]
fn a_limit_below_twice_the_measured_time_is_named_and_the_run_still_passes() {
    let dir = repo(
        r#"{"schema_version":"1.0","targets":[
          {"name":"slow","runner":"custom","timeout_seconds":16,"modes":{"quick":{"command":"sleep 9"}}},
          {"name":"brisk","runner":"custom","modes":{"quick":{"command":"true"}}}
        ]}"#,
    );
    let home = tempfile::tempdir().unwrap();
    let output = run(
        dir.path(),
        home.path(),
        &["test", "--mode", "quick", "--strict"],
    );
    let text = stderr(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    let warnings: Vec<_> = text.lines().filter(|l| l.contains("warning:")).collect();
    assert_eq!(warnings.len(), 1, "{text}");
    for part in ["'slow' ran for ", "limit is 16 s", "timeout_seconds"] {
        assert!(warnings[0].contains(part), "{part}: {}", warnings[0]);
    }
}

/// `--would-run` names the targets a run in that mode would execute here,
/// and runs none: a disabled target never counts, one with `ci_skip` counts
/// only outside CI, and a config the gate would refuse is refused.
#[cfg(unix)]
#[test]
fn would_run_names_the_targets_of_a_mode_without_running_them() {
    let config = |targets: &str| format!(r#"{{"schema_version":"1.0","targets":[{targets}]}}"#);
    let modes = r#""runner":"custom","modes":{"essential":{"command":"touch ran"},"full":{"command":"touch ran"}}"#;
    let on = format!(r#"{{"name":"on",{modes}}}"#);
    let off = format!(r#"{{"name":"off","enabled":false,{modes}}}"#);
    let local = format!(r#"{{"name":"local","ci_skip":true,{modes}}}"#);
    let needs = format!(r#"{{"name":"needs","requires":["local"],{modes}}}"#);
    let local_needs =
        format!(r#"{{"name":"local-needs","ci_skip":true,"requires":["local"],{modes}}}"#);
    let long =
        r#"{"name":"long","runner":"custom","modes":{"full":{"command":"touch ran"}}}"#.to_string();
    for (targets, ci, code, names) in [
        (format!("{on},{off},{local},{long}"), "true", 0, "on\n"),
        (
            format!("{on},{off},{local},{long}"),
            "false",
            0,
            "on\nlocal\n",
        ),
        (format!("{off},{local},{long}"), "true", 3, ""),
        (format!("{needs},{local}"), "true", 1, ""),
        // A target that CI skips asks for nothing there.
        (format!("{local_needs},{local},{long}"), "true", 3, ""),
        (format!("{on},{local_needs},{local}"), "true", 0, "on\n"),
        ("not json".to_string(), "true", 1, ""),
        (String::new(), "true", 3, ""),
    ] {
        let dir = repo(&config(&targets));
        let home = dir.path().join("home");
        let output = command(
            dir.path(),
            &home,
            &["test", "--mode", "essential", "--would-run"],
        )
        .env("CI", ci)
        .output()
        .unwrap();
        let text = stderr(&output);
        assert_eq!(output.status.code(), Some(code), "{targets}, {ci}: {text}");
        assert_eq!(String::from_utf8_lossy(&output.stdout), names, "{targets}");
        for left in ["ran", "target", "home"] {
            assert!(!dir.path().join(left).exists(), "{targets} left {left}");
        }
    }

    // Exit 3 alone says that no target would run. A codeflow that does not
    // know the question ends with 2, and a repository that cannot be read
    // ends with 1.
    let dir = repo(&config(&on));
    std::fs::write(dir.path().join(".git/config"), "[broken\n").unwrap();
    let home = dir.path().join("home");
    let args = ["test", "--mode", "essential", "--would-run"];
    let output = command(dir.path(), &home, &args).output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(stderr(&output).contains("codeflow: "), "{output:?}");
}

/// What a spawned gate has written to stdout, read to the end on its own
/// thread (`join` returns the bytes once the gate has exited).
type Stdout = std::thread::JoinHandle<Vec<u8>>;

/// Spawn with both outputs piped and drained while the gate runs, so a gate
/// whose output outgrows a small pipe buffer is never stalled by the test
/// (issue 100). Returns the child, a receiver of its stderr lines and its
/// stdout.
fn spawn(mut cmd: Command) -> (Child, Receiver<String>, Stdout) {
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("codeflow spawns");
    let stdout = drain_pipe(child.stdout.take());
    let rx = drain_lines(child.stderr.take());
    (child, rx, stdout)
}

/// The helper that every gate test spawns through reads both streams while
/// the child runs: a child that writes a mebibyte to each, far past any pipe
/// buffer, still exits. With a reader missing, it blocks in `write` and the
/// bound below fails the test (issue 100).
#[cfg(unix)]
#[test]
fn the_spawn_helper_drains_both_streams_past_a_pipe_buffer() {
    let mut cmd = Command::new("sh");
    cmd.args([
        "-c",
        "yes out | head -c 1048576; yes err | head -c 1048576 >&2",
    ]);
    let (mut child, rx, stdout) = spawn(cmd);
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if started.elapsed() > Duration::from_secs(60) {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("the child blocked on a pipe: a stream is not drained while the test waits");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(status.success());
    assert_eq!(stdout.join().unwrap().len(), 1_048_576);
    assert_eq!(rx.iter().count(), 1_048_576 / 4);
}

/// Wait for a stderr line containing `needle`; panics after five minutes in
/// all, which only a hang takes. Other lines do not extend the wait.
fn wait_for(rx: &Receiver<String>, needle: &str) -> String {
    wait_for_until(rx, needle, Instant::now() + Duration::from_secs(300))
}

fn wait_for_until(rx: &Receiver<String>, needle: &str, end: Instant) -> String {
    loop {
        // Checked here too: `recv_timeout` still returns a line that is
        // already queued when no time is left.
        let left = end.saturating_duration_since(Instant::now());
        assert!(
            !left.is_zero(),
            "no stderr line containing {needle:?} before the wait ended"
        );
        match rx.recv_timeout(left) {
            Ok(line) if line.contains(needle) => return line,
            Ok(_) => {}
            Err(e) => panic!("no stderr line containing {needle:?}: {e}"),
        }
    }
}

/// A gate that keeps writing other lines does not keep the wait alive.
#[test]
#[should_panic(expected = "no stderr line containing \"wanted\"")]
fn other_lines_do_not_extend_the_wait_for_a_line() {
    let (send, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        // Ends when the receiver is gone, or after a minute of lines.
        for _ in 0..6_000 {
            if send.send("other".to_string()).is_err() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = send.send("wanted".to_string());
    });
    wait_for_until(&rx, "wanted", Instant::now() + Duration::from_millis(200));
}

fn start(name: &str, mode: &str) -> String {
    format!("[codeflow test] starting target '{name}' ({mode} mode)")
}

#[cfg(unix)]
const TWO_SLEEPERS: &str = r#"{"schema_version": "1.0", "targets": [
  {"name": "first", "runner": "custom", "modes": {"full": {"command": "sleep 1"}}},
  {"name": "second", "runner": "custom", "modes": {"full": {"command": "sleep 1"}}}
]}"#;

#[cfg(unix)]
#[test]
fn sequential_start_lines_precede_each_target_and_stdout_is_unchanged() {
    let dir = repo(TWO_SLEEPERS);
    let home = tempfile::tempdir().unwrap();
    let (mut child, rx, out) = spawn(command(dir.path(), home.path(), &["test"]));

    assert_eq!(wait_for(&rx, "'first'"), start("first", "full"));
    assert!(
        child.try_wait().unwrap().is_none(),
        "the start line arrived while the first target was still running"
    );
    assert_eq!(wait_for(&rx, "'second'"), start("second", "full"));
    assert!(
        child.try_wait().unwrap().is_none(),
        "the start line arrived before the second target finished"
    );

    let status = child.wait().unwrap();
    assert_eq!(status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&out.join().unwrap()).into_owned();
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 3, "stdout: {stdout}");
    assert!(
        lines[0].starts_with("target first: ok Passed (exit 0, "),
        "{stdout}"
    );
    assert!(
        lines[1].starts_with("target second: ok Passed (exit 0, "),
        "{stdout}"
    );
    assert_eq!(lines[2], "test gate: ok Passed (executed 2; skipped 0)");
    assert!(
        !stdout.contains("[codeflow test]"),
        "start lines stay off stdout"
    );
}

#[cfg(unix)]
#[test]
fn parallel_start_lines_are_whole_lines() {
    let config = TWO_SLEEPERS.replace(
        r#""schema_version": "1.0","#,
        r#""schema_version": "1.0", "execution": {"parallel": true},"#,
    );
    let dir = repo(&config);
    let home = tempfile::tempdir().unwrap();
    let output = run(dir.path(), home.path(), &["test"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let err = stderr(&output);
    let mut starts: Vec<&str> = err
        .lines()
        .filter(|l| l.contains("starting target"))
        .collect();
    starts.sort_unstable();
    assert_eq!(
        starts,
        vec![start("first", "full"), start("second", "full")],
        "{err}"
    );
}

#[cfg(unix)]
#[test]
fn a_killed_gate_has_already_named_its_running_target() {
    let dir = repo(
        r#"{"schema_version": "1.0", "targets": [
  {"name": "sleeper", "runner": "custom", "modes": {"full": {"command": "sleep 5"}}}
]}"#,
    );
    let home = tempfile::tempdir().unwrap();
    let (mut child, rx, _stdout) = spawn(command(dir.path(), home.path(), &["test"]));
    let named = wait_for(&rx, "starting target");
    assert_eq!(named, start("sleeper", "full"));
    assert!(child.try_wait().unwrap().is_none(), "still running");
    child.kill().unwrap();
    child.wait().unwrap();
    let rest: Vec<String> = rx.try_iter().collect();
    // The line was read from the partial stderr of a killed process.
    assert!(rest.iter().all(|l| !l.contains("test gate:")), "{rest:?}");
}

#[test]
fn skipped_and_disabled_targets_print_no_start_line() {
    let dir = repo(
        r#"{"schema_version": "1.0", "targets": [
  {"name": "runs", "runner": "custom", "modes": {"full": {"command": "exit 0"}}},
  {"name": "off", "runner": "custom", "enabled": false, "modes": {"full": {"command": "exit 0"}}},
  {"name": "ci-only-skip", "runner": "custom", "ci_skip": true, "ci_skip_reason": "local only",
   "modes": {"full": {"command": "exit 0"}}},
  {"name": "quick-only", "runner": "custom", "modes": {"quick": {"command": "exit 0"}}}
]}"#,
    );
    let home = tempfile::tempdir().unwrap();
    let output = command(dir.path(), home.path(), &["test"])
        .env("CI", "true")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let err = stderr(&output);
    let starts: Vec<&str> = err
        .lines()
        .filter(|l| l.contains("starting target"))
        .collect();
    assert_eq!(starts, vec![start("runs", "full")], "{err}");
}

#[cfg(unix)]
const HOLDER: &str = r#"{"schema_version": "1.0", "targets": [
  {"name": "holder", "runner": "custom", "modes": {"full": {"command": "sleep 3"}}}
]}"#;
const QUICK_PASS: &str = r#"{"schema_version": "1.0", "targets": [
  {"name": "pass", "runner": "custom", "modes": {"full": {"command": "exit 0"}}}
]}"#;

#[cfg(unix)]
#[test]
fn a_second_full_gate_runs_beside_the_first() {
    let home = tempfile::tempdir().unwrap();
    let first = repo(HOLDER);
    let (mut child, rx, _stdout) = spawn(command(
        first.path(),
        home.path(),
        &["test", "--mode", "full"],
    ));
    // The slot is taken before any target starts.
    wait_for(&rx, "starting target 'holder'");

    // Another repository on the same machine runs at once (TSK-1145).
    let other = repo(QUICK_PASS);
    let beside = run(other.path(), home.path(), &["test", "--mode", "full"]);
    let err = stderr(&beside);
    assert_eq!(beside.status.code(), Some(0), "{err}");
    assert!(err.contains("starting target 'pass'"), "{err}");

    // The same repository from a sandbox without the home folder: the
    // repository folder admits it beside the first gate too.
    let other_home = tempfile::tempdir().unwrap();
    let same_repo = run(first.path(), other_home.path(), &["test"]);
    assert_eq!(same_repo.status.code(), Some(0), "{}", stderr(&same_repo));

    // Quick mode with only light work takes no slot.
    let quick = repo(
        r#"{"schema_version": "1.0", "targets": [
  {"name": "q", "runner": "custom", "modes": {"quick": {"command": "exit 0"}}}]}"#,
    );
    let q = run(quick.path(), home.path(), &["test", "--mode", "quick"]);
    assert_eq!(q.status.code(), Some(0), "{}", stderr(&q));

    let done = child.wait().unwrap();
    assert_eq!(done.code(), Some(0));
}

#[cfg(unix)]
#[test]
fn a_killed_gate_keeps_its_lock_until_its_target_exits() {
    killed_gate_keeps_its_lock_until_its_target_exits("full");
    killed_gate_keeps_its_lock_until_its_target_exits("essential");
}

/// TSK-1256: a full-gate target that outlives its killed gate keeps an older
/// binary's exclusive take of `full-gate.lock` refused until its process
/// group ends. The older take is simulated as 3.1 makes it: `flock`
/// exclusive, without waiting.
#[cfg(unix)]
#[test]
fn a_killed_gates_surviving_target_keeps_older_binaries_out() {
    use std::os::fd::AsRawFd;
    let home = tempfile::tempdir().unwrap();
    let first = repo(
        r#"{"schema_version": "1.0", "targets": [
  {"name": "survivor", "runner": "custom",
   "modes": {"full": {"command": "echo $$ > group.txt; sleep 30"}}}
]}"#,
    );
    let (mut gate, rx, _stdout) = spawn(command(
        first.path(),
        home.path(),
        &["test", "--mode", "full"],
    ));
    wait_for(&rx, "starting target 'survivor'");
    let group_file = first.path().join("group.txt");
    let group = (0..200)
        .find_map(|_| {
            let text = std::fs::read_to_string(&group_file).unwrap_or_default();
            let parsed = text.trim().parse::<u32>().ok();
            if parsed.is_none() {
                std::thread::sleep(Duration::from_millis(50));
            }
            parsed
        })
        .expect("the target wrote its group");
    gate.kill().unwrap();
    gate.wait().unwrap();
    let alive = |g: u32| {
        Command::new("kill")
            .args(["-0", "--", &format!("-{g}")])
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success()
    };
    assert!(alive(group), "the target outlived its gate");

    let fence = home.path().join("locks/full-gate.lock");
    let older_take = || {
        let file = std::fs::File::open(&fence).unwrap();
        // SAFETY: flock on a descriptor this closure owns; it closes on drop.
        unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) == 0 }
    };
    assert!(
        !older_take(),
        "an older binary's gate must stay out while the killed gate's target runs"
    );

    Command::new("kill")
        .args(["-KILL", "--", &format!("-{group}")])
        .status()
        .unwrap();
    let freed = (0..100).any(|_| {
        if older_take() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
        false
    });
    assert!(freed, "the fence frees once the target's group ends");
}

/// TSK-1256 R1: an older binary's gate that was killed while its target ran
/// leaves the target's group in its record. That target runs alone, as its
/// gate did, so a new full gate refuses at once and starts no target until
/// the group ends.
#[cfg(unix)]
#[test]
fn an_older_gates_surviving_target_keeps_a_new_gate_out() {
    use std::os::unix::process::CommandExt;
    let home = tempfile::tempdir().unwrap();
    let root = repo(
        r#"{"schema_version": "1.0", "targets": [
  {"name": "marker", "runner": "custom",
   "modes": {"full": {"command": "touch ran"}}}
]}"#,
    );
    let mut survivor = Command::new("sleep")
        .arg("30")
        .process_group(0)
        .spawn()
        .unwrap();
    let group = survivor.id();
    // The record a 3.1 gate keeps inside its lock file; its pid is gone.
    let locks = home.path().join("locks");
    std::fs::create_dir_all(&locks).unwrap();
    std::fs::write(
        locks.join("full-gate.lock"),
        format!("pid=999999\nstarted=1\nmode=full\ngroup={group}\n"),
    )
    .unwrap();
    let refused = run(root.path(), home.path(), &["test", "--mode", "full"]);
    assert_eq!(refused.status.code(), Some(1), "{}", stderr(&refused));
    let message = stderr(&refused);
    assert!(message.contains("older CodeFlow binary"), "{message}");
    assert!(
        message.contains(&format!("process groups {group}")),
        "{message}"
    );
    assert!(message.contains("last recorded holder"), "{message}");
    assert!(
        !root.path().join("ran").exists(),
        "no target starts while the survivor lives"
    );
    assert!(!locks.join("full-gate-1.lock").exists(), "no slot is taken");

    survivor.kill().unwrap();
    survivor.wait().unwrap();
    let admitted = run(root.path(), home.path(), &["test", "--mode", "full"]);
    assert!(admitted.status.success(), "{}", stderr(&admitted));
    assert!(
        root.path().join("ran").exists(),
        "the target runs once it ends"
    );
}

/// An older binary's take of the fence in `home`: a fresh open of
/// `full-gate.lock`, locked exclusively without waiting, then released.
#[cfg(unix)]
fn older_take(home: &Path) -> bool {
    use std::os::fd::AsRawFd;
    let file = std::fs::File::open(home.join("locks/full-gate.lock")).unwrap();
    // SAFETY: flock on a descriptor this function owns; it closes on drop.
    unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) == 0 }
}

/// The pid a target wrote to `file`, waiting for it.
#[cfg(unix)]
fn written_pid(file: &Path) -> u32 {
    (0..400)
        .find_map(|_| {
            let parsed = std::fs::read_to_string(file)
                .unwrap_or_default()
                .trim()
                .parse::<u32>()
                .ok();
            if parsed.is_none() {
                std::thread::sleep(Duration::from_millis(25));
            }
            parsed
        })
        .expect("the target wrote the pid")
}

/// Whether process `pid` still runs.
#[cfg(unix)]
fn pid_runs(pid: u32) -> bool {
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stderr(Stdio::null())
        .status()
        .unwrap()
        .success()
}

/// Ends process `pid` and asserts the fence frees once it has ended.
#[cfg(unix)]
fn end_and_expect_the_fence_free(home: &Path, pid: u32) {
    Command::new("kill")
        .args(["-KILL", &pid.to_string()])
        .status()
        .unwrap();
    let freed = (0..200).any(|_| {
        if older_take(home) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(25));
        false
    });
    assert!(freed, "the fence frees once the descendant ends");
}

/// TSK-1256 R1-B: the target's shell exits and leaves a grandchild that
/// keeps the output pipes, and the gate is killed while it drains them.
/// The grandchild inherited the fence, so older binaries stay out until it
/// ends, with no process of the gate left.
#[cfg(unix)]
#[test]
fn a_grandchild_that_outlives_its_shell_and_a_killed_gate_keeps_older_binaries_out() {
    let home = tempfile::tempdir().unwrap();
    let root = repo(
        r#"{"schema_version": "1.0", "targets": [
  {"name": "parent", "runner": "custom",
   "modes": {"full": {"command": "sleep 30 & echo $! > grandchild.txt; exit 0"}}}
]}"#,
    );
    let (mut gate, rx, _stdout) = spawn(command(
        root.path(),
        home.path(),
        &["test", "--mode", "full"],
    ));
    wait_for(&rx, &start("parent", "full"));
    let grandchild = written_pid(&root.path().join("grandchild.txt"));
    // The shell has exited; the gate waits for the pipes the grandchild
    // still holds.
    std::thread::sleep(Duration::from_millis(500));
    assert!(gate.try_wait().unwrap().is_none(), "the gate is draining");
    gate.kill().unwrap();
    gate.wait().unwrap();
    assert!(pid_runs(grandchild), "the grandchild outlived its gate");
    assert!(
        !older_take(home.path()),
        "an older gate must stay out while the grandchild runs"
    );
    end_and_expect_the_fence_free(home.path(), grandchild);
}

/// TSK-1256 R1-B: a gate that completes normally while a descendant with
/// redirected output still runs leaves the fence held by that descendant.
#[cfg(unix)]
#[test]
fn a_descendant_that_outlives_a_completed_gate_keeps_older_binaries_out() {
    let home = tempfile::tempdir().unwrap();
    let root = repo(
        r#"{"schema_version": "1.0", "targets": [
  {"name": "parent", "runner": "custom",
   "modes": {"full": {"command": "sleep 30 > /dev/null 2>&1 & echo $! > grandchild.txt; exit 0"}}}
]}"#,
    );
    let done = run(root.path(), home.path(), &["test", "--mode", "full"]);
    assert!(done.status.success(), "{}", stderr(&done));
    let grandchild = written_pid(&root.path().join("grandchild.txt"));
    assert!(pid_runs(grandchild), "the descendant outlived its gate");
    assert!(
        !older_take(home.path()),
        "an older gate must stay out while the descendant runs"
    );
    end_and_expect_the_fence_free(home.path(), grandchild);
}

/// TSK-1256 R1-A: a completed new run leaves `full-gate.record`; a 3.1
/// gate killed afterwards leaves its surviving target's group only in the
/// record inside `full-gate.lock`. A reserve is still refused before it
/// takes a slot or the host, and starts nothing.
#[cfg(unix)]
#[test]
fn a_3_1_orphan_behind_a_completed_runs_record_refuses_a_reserve() {
    use std::os::unix::process::CommandExt;
    let home = tempfile::tempdir().unwrap();
    let root = repo(
        r#"{"schema_version": "1.0", "targets": [
  {"name": "quick", "runner": "custom", "modes": {"full": {"command": "true"}}}
]}"#,
    );
    let done = run(root.path(), home.path(), &["test", "--mode", "full"]);
    assert!(done.status.success(), "{}", stderr(&done));
    let locks = home.path().join("locks");
    assert!(
        std::fs::read_to_string(locks.join("full-gate.record"))
            .unwrap()
            .contains("pid="),
        "the completed run's record stays"
    );
    let slot_record = std::fs::read_to_string(locks.join("full-gate-1.record")).unwrap();
    let mut survivor = Command::new("sleep")
        .arg("30")
        .process_group(0)
        .spawn()
        .unwrap();
    let group = survivor.id();
    std::fs::write(
        locks.join("full-gate.lock"),
        format!("pid=999999\nstarted=1\ngroup={group}\n"),
    )
    .unwrap();
    let refused = run(
        root.path(),
        home.path(),
        &["reserve", "--", "touch", "reserved-ran"],
    );
    assert_ne!(refused.status.code(), Some(0), "{}", stderr(&refused));
    let message = stderr(&refused);
    assert!(message.contains("older CodeFlow binary"), "{message}");
    assert!(
        message.contains(&format!("process groups {group}")),
        "{message}"
    );
    assert!(!root.path().join("reserved-ran").exists());
    assert_eq!(
        std::fs::read_to_string(locks.join("full-gate-1.record")).unwrap(),
        slot_record,
        "no slot was taken"
    );
    assert!(
        !locks.join("full-gate-2.lock").exists(),
        "no slot was taken"
    );
    survivor.kill().unwrap();
    survivor.wait().unwrap();
    let admitted = run(
        root.path(),
        home.path(),
        &["reserve", "--", "touch", "reserved-ran"],
    );
    assert!(admitted.status.success(), "{}", stderr(&admitted));
    assert!(root.path().join("reserved-ran").exists());
}

/// TSK-1256, TSK-1318, Windows: when a gate is killed, its fence watcher ends
/// the job that holds the target and its grandchild, and an older binary's
/// exclusive take of `full-gate.lock` succeeds only once both are gone, never
/// while one still runs.
#[cfg(windows)]
#[test]
fn a_killed_gates_target_tree_ends_before_older_binaries_get_in() {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        LockFileEx, UnlockFileEx, LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY,
    };
    use windows_sys::Win32::System::IO::OVERLAPPED;
    // An older binary's take: the byte at offset 1 << 40, exclusively.
    let older_take = |path: &Path| -> bool {
        let Ok(file) = std::fs::File::open(path) else {
            return false;
        };
        // SAFETY: OVERLAPPED is plain data; zero is a valid start.
        let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
        overlapped.Anonymous.Anonymous.OffsetHigh = 1 << 8;
        // SAFETY: the handle is open for this call and the OVERLAPPED
        // outlives it; FAIL_IMMEDIATELY makes the call synchronous.
        let taken = unsafe {
            LockFileEx(
                file.as_raw_handle(),
                LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
                0,
                1,
                0,
                &raw mut overlapped,
            )
        } != 0;
        if taken {
            // SAFETY: as above; this releases the byte just locked.
            unsafe { UnlockFileEx(file.as_raw_handle(), 0, 1, 0, &raw mut overlapped) };
        }
        taken
    };
    let home = tempfile::tempdir().unwrap();
    let root = repo(
        r#"{"schema_version": "1.0", "targets": [
  {"name": "tree", "runner": "custom",
   "modes": {"full": {"command": "powershell -NoProfile -NonInteractive -Command \"Set-Content -Path pid.txt -Value $PID; $c = Start-Process -PassThru -NoNewWindow powershell -ArgumentList '-NoProfile','-NonInteractive','-Command','Start-Sleep -Seconds 900'; Set-Content -Path grandchild.txt -Value $c.Id; Start-Sleep -Seconds 900\""}}}
]}"#,
    );
    let (child, rx, _stdout) = spawn(command(
        root.path(),
        home.path(),
        &["test", "--mode", "full"],
    ));
    let mut gate = EndGate(child);
    let target = wait_for_target_pid(&mut gate.0, &rx, &root.path().join("pid.txt"));
    let grandchild = wait_for_target_pid(&mut gate.0, &rx, &root.path().join("grandchild.txt"));
    let _end = (EndTarget(Some(target)), EndTarget(Some(grandchild)));
    let fence = home.path().join("locks").join("full-gate.lock");
    let mut tree = [
        TreeProcess::watch("target", target),
        TreeProcess::watch("grandchild", grandchild),
    ];
    assert!(tree.iter().all(TreeProcess::runs));
    assert!(
        !older_take(&fence),
        "the running gate keeps older binaries out"
    );
    let killed = Instant::now();
    gate.0.kill().unwrap();
    gate.0.wait().unwrap();
    let kill_to_gate_end = killed.elapsed();
    // Only a tree that is never ended takes five minutes. The tree sleeps for
    // longer, so it cannot end by itself before this deadline.
    let deadline = Instant::now() + Duration::from_secs(300);
    let mut refused_takes = 0_u32;
    loop {
        let alive_before = tree.iter().any(TreeProcess::runs);
        let taken = older_take(&fence);
        let kill_to_take = killed.elapsed();
        let alive_after: Vec<String> = tree
            .iter()
            .filter(|process| process.runs())
            .map(TreeProcess::name)
            .collect();
        if taken {
            let ends: Vec<String> = tree
                .iter_mut()
                .map(|process| process.kill_to_end(killed))
                .collect();
            let timing = format!(
                "kill to gate end {} ms; kill to take {} ms after {refused_takes} refused \
                 takes; {}",
                kill_to_gate_end.as_millis(),
                kill_to_take.as_millis(),
                ends.join("; ")
            );
            println!("killed gate timing: {timing}");
            assert!(
                alive_after.is_empty(),
                "an older take succeeded while the killed gate's target tree still ran \
                 (alive before the take: {alive_before}; alive after the take: {}; {timing})",
                alive_after.join(", ")
            );
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the fence never freed after the gate was killed (tree alive: {alive_after:?})"
        );
        refused_takes += 1;
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!tree.iter().any(TreeProcess::runs));
}

/// One process of a killed gate's tree, read through a handle opened while
/// it runs (TSK-1318). The open handle keeps its process ID from being
/// reused, and the handle is signaled when the process has terminated, so
/// neither a recycled ID nor the delay of listing processes changes a
/// reading. A thread records the moment the process ends.
#[cfg(windows)]
struct TreeProcess {
    role: &'static str,
    pid: u32,
    handle: std::sync::Arc<std::os::windows::io::OwnedHandle>,
    ended: Option<std::thread::JoinHandle<Option<Instant>>>,
}

#[cfg(windows)]
impl TreeProcess {
    /// How long the thread waits for the process to end, in milliseconds:
    /// past the test's own 60 second bound.
    const END_BOUND_MS: u32 = 70_000;

    fn watch(role: &'static str, pid: u32) -> Self {
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
        use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
        use windows_sys::Win32::System::Threading::{
            OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
        };
        // SAFETY: requests only synchronization access, with handle
        // inheritance disabled. This does not change the process.
        let raw = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
        assert!(
            !raw.is_null(),
            "the {role} (pid {pid}) can be opened: {}",
            std::io::Error::last_os_error()
        );
        // SAFETY: OpenProcess returned a valid handle, owned here exactly once.
        let handle = std::sync::Arc::new(unsafe { OwnedHandle::from_raw_handle(raw) });
        let waited = std::sync::Arc::clone(&handle);
        let ended = std::thread::spawn(move || {
            // SAFETY: the Arc keeps the handle open throughout the wait.
            let status = unsafe { WaitForSingleObject(waited.as_raw_handle(), Self::END_BOUND_MS) };
            (status == WAIT_OBJECT_0).then(Instant::now)
        });
        Self {
            role,
            pid,
            handle,
            ended: Some(ended),
        }
    }

    /// Whether the process still runs. Only a signaled handle reads as ended,
    /// so a failed wait counts as running.
    fn runs(&self) -> bool {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
        use windows_sys::Win32::System::Threading::WaitForSingleObject;
        // SAFETY: the handle is open for the call, which does not wait.
        unsafe { WaitForSingleObject(self.handle.as_raw_handle(), 0) != WAIT_OBJECT_0 }
    }

    fn name(&self) -> String {
        format!("{} (pid {})", self.role, self.pid)
    }

    /// The time from `killed` to this process's end, waiting for it.
    fn kill_to_end(&mut self, killed: Instant) -> String {
        let ended = self
            .ended
            .take()
            .and_then(|thread| thread.join().ok())
            .flatten();
        let name = self.name();
        match ended {
            Some(ended) => format!(
                "{name} kill to end {} ms",
                ended.saturating_duration_since(killed).as_millis()
            ),
            None => format!(
                "{name} had not ended {} s after it was first watched",
                Self::END_BOUND_MS / 1000
            ),
        }
    }
}

#[cfg(unix)]
fn killed_gate_keeps_its_lock_until_its_target_exits(mode: &str) {
    let home = tempfile::tempdir().unwrap();
    // The target records its process group (the shell's pid leads it), then
    // outlives the gate that started it.
    let first = repo(
        &r#"{"schema_version": "1.0", "targets": [
  {"name": "survivor", "runner": "custom",
   "modes": {"full": {"command": "echo $$ > group.txt; sleep 30"}}}
]}"#
        .replace("full", mode),
    );
    let (mut gate, rx, _stdout) = spawn(command(
        first.path(),
        home.path(),
        &["test", "--mode", mode],
    ));
    wait_for(&rx, "starting target 'survivor'");
    let group_file = first.path().join("group.txt");
    let group = (0..200)
        .find_map(|_| {
            let text = std::fs::read_to_string(&group_file).unwrap_or_default();
            let parsed = text.trim().parse::<u32>().ok();
            if parsed.is_none() {
                std::thread::sleep(Duration::from_millis(50));
            }
            parsed
        })
        .expect("the target wrote its group");
    // The gate records the group in its holder record just after the target
    // starts, and the target can write its file first: wait for the record
    // before killing the gate, or the kill can land between the two.
    let lock_file = home.path().join("locks/full-gate-1.record");
    let recorded = (0..200).any(|_| {
        let text = std::fs::read_to_string(&lock_file).unwrap_or_default();
        let found = text.lines().any(|l| l == format!("group={group}"));
        if !found {
            std::thread::sleep(Duration::from_millis(50));
        }
        found
    });
    assert!(recorded, "the gate recorded the target's group");

    gate.kill().unwrap();
    gate.wait().unwrap();
    let alive = |g: u32| {
        Command::new("kill")
            .args(["-0", "--", &format!("-{g}")])
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success()
    };
    assert!(alive(group), "the target outlived its gate");

    // Its gate process is gone, so the OS released its slot, but its target
    // still runs: the slot counts as busy, so a second run takes the next
    // slot and counts two heavy runs on the host, from any repository.
    let other = repo(&QUICK_PASS.replace("full", mode));
    for dir in [other.path(), first.path()] {
        let beside = run(dir, home.path(), &["test", "--mode", mode]);
        let err = stderr(&beside);
        assert_eq!(beside.status.code(), Some(0), "{err}");
        assert!(home.path().join("locks/full-gate-2.lock").exists(), "{err}");
        assert!(
            std::fs::read_to_string(&lock_file)
                .unwrap()
                .contains(&format!("group={group}")),
            "the surviving target's record stays"
        );
    }

    // Once the group exits, the lock is stale and is reclaimed.
    Command::new("kill")
        .args(["-KILL", "--", &format!("-{group}")])
        .status()
        .unwrap();
    let gone = (0..100).any(|_| {
        let alive_now = alive(group);
        if alive_now {
            std::thread::sleep(Duration::from_millis(50));
        }
        !alive_now
    });
    assert!(gone, "the target group exited");
    let after = run(other.path(), home.path(), &["test", "--mode", mode]);
    let err = stderr(&after);
    assert_eq!(after.status.code(), Some(0), "{err}");
    assert!(err.contains("reclaimed a stale gate lock"), "{err}");
}

/// A long target whose recorded pid is the one to watch: on Unix the shell
/// that leads the target's process group, on Windows the target's
/// grandchild (`cmd.exe` runs `powershell`), so its end shows the tree ended.
#[cfg(unix)]
const LONG_TARGET: &str = r#"{"schema_version": "1.0", "targets": [
  {"name": "long", "runner": "custom",
   "modes": {"full": {"command": "echo $$ > pid.txt; sleep 30"}}}
]}"#;
#[cfg(windows)]
const LONG_TARGET: &str = r#"{"schema_version": "1.0", "targets": [
  {"name": "long", "runner": "custom",
   "modes": {"full": {"command": "powershell -NoProfile -NonInteractive -Command \"Set-Content -Path pid.txt -Value $PID; Start-Sleep -Seconds 120\""}}}
]}"#;

/// Whether the process (Windows) or process group (Unix) `pid` still runs.
fn still_runs(pid: u32) -> bool {
    if cfg!(windows) {
        let out = Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
            .output()
            .expect("tasklist runs");
        String::from_utf8_lossy(&out.stdout).contains(&format!("\"{pid}\""))
    } else {
        Command::new("kill")
            .args(["-0", "--", &format!("-{pid}")])
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success()
    }
}

/// A spawned gate that the test ends on every exit path, a panic included, so
/// a failed wait leaves no gate running (on Windows its target tree ends with
/// it).
struct EndGate(Child);

impl Drop for EndGate {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// How long [`wait_for_target_pid`] waits for the target to record its pid.
/// It is a backstop: the wait ends sooner when the gate exits.
const TARGET_PID_BOUND: Duration = Duration::from_secs(60);

/// The stderr lines still arriving from a gate that has exited, read until
/// its drain thread ends (or, at most, a minute without a line).
fn stderr_after_exit(rx: &Receiver<String>) -> String {
    let mut lines = Vec::new();
    while let Ok(line) = rx.recv_timeout(Duration::from_secs(60)) {
        lines.push(line);
    }
    lines.join("\n")
}

/// Wait for the target of `gate` to record its pid in `pid_file`. A gate that
/// exits first fails the wait at once with its status, whether a pid had
/// been recorded, and its stderr; the bound fails it with what was not
/// observed.
fn target_pid(
    gate: &mut Child,
    rx: &Receiver<String>,
    pid_file: &Path,
    bound: Duration,
) -> Result<u32, String> {
    let started = Instant::now();
    loop {
        // The exit is read first, so the pid file read after it is final.
        let exited = gate.try_wait().map_err(|error| error.to_string())?;
        let held = std::fs::read_to_string(pid_file);
        let pid = held
            .as_ref()
            .ok()
            .and_then(|text| text.trim().parse::<u32>().ok());
        if let Some(status) = exited {
            let recorded = pid.map_or_else(
                || "before its target recorded a pid".to_string(),
                |pid| format!("after its target recorded pid {pid}"),
            );
            return Err(format!(
                "the gate ended ({status}) {recorded}; {} held {held:?}; its stderr:\n{}",
                pid_file.display(),
                stderr_after_exit(rx)
            ));
        }
        if let Some(pid) = pid {
            return Ok(pid);
        }
        if started.elapsed() >= bound {
            let stderr: Vec<String> = rx.try_iter().collect();
            return Err(format!(
                "no pid after {bound:?} and the gate was still running; {} held {held:?}; its stderr so far:\n{}\nnot observed: whether the target's start or PowerShell's start was the slow step",
                pid_file.display(),
                stderr.join("\n")
            ));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn wait_for_target_pid(gate: &mut Child, rx: &Receiver<String>, pid_file: &Path) -> u32 {
    target_pid(gate, rx, pid_file, TARGET_PID_BOUND).unwrap_or_else(|message| panic!("{message}"))
}

/// Ends the recorded target (its process group on Unix, its process tree on
/// Windows) when a test fails after the pid was read, unless the test saw it
/// end.
struct EndTarget(Option<u32>);

impl Drop for EndTarget {
    fn drop(&mut self) {
        let Some(pid) = self.0.take() else { return };
        let _ = if cfg!(windows) {
            Command::new("taskkill")
                .args(["/PID", &pid.to_string(), "/T", "/F"])
                .output()
        } else {
            Command::new("kill")
                .args(["-KILL", "--", &format!("-{pid}")])
                .output()
        };
    }
}

/// A gate that writes a pid, one stderr line and exits at once is reported
/// with that pid and that line, never as ended before the pid.
#[cfg(unix)]
#[test]
fn a_gate_that_exits_after_its_pid_reports_the_pid_and_its_stderr() {
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = Command::new("sh");
    cmd.args(["-c", "echo 4242 > pid.txt; echo gate-said-boom >&2; exit 3"])
        .current_dir(dir.path());
    let (child, rx, _stdout) = spawn(cmd);
    let mut gate = EndGate(child);
    // The wait reports an exit only once it sees one, so let the gate finish
    // first; a gate still running with its pid written is correctly answered
    // with that pid.
    gate.0.wait().unwrap();
    let message = target_pid(
        &mut gate.0,
        &rx,
        &dir.path().join("pid.txt"),
        Duration::from_secs(120),
    )
    .unwrap_err();
    assert!(
        message.contains("after its target recorded pid 4242"),
        "{message}"
    );
    assert!(message.contains("4242"), "the pid file text: {message}");
    assert!(message.contains("gate-said-boom"), "{message}");
    assert!(message.contains("exit status: 3"), "{message}");
}

/// A gate that exits before any pid fails the wait at once, with its stderr.
#[cfg(unix)]
#[test]
fn a_gate_that_exits_before_a_pid_fails_the_wait_with_its_stderr() {
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = Command::new("sh");
    cmd.args(["-c", "echo gate-said-boom >&2; exit 3"])
        .current_dir(dir.path());
    let (child, rx, _stdout) = spawn(cmd);
    let mut gate = EndGate(child);
    let message = target_pid(
        &mut gate.0,
        &rx,
        &dir.path().join("pid.txt"),
        Duration::from_secs(120),
    )
    .unwrap_err();
    assert!(
        message.contains("before its target recorded a pid"),
        "{message}"
    );
    assert!(message.contains("gate-said-boom"), "{message}");
    assert!(!message.contains("still running"), "{message}");
}

/// TSK-142 AC-5 (journey): in a freshly scaffolded project driven by the
/// real binary, a full gate killed during a long target: on Windows the
/// target's tree ends with the gate; on Unix the target's slot stays busy
/// until its process group exits, so a second gate counts it (TSK-1145).
/// The next full gate then runs.
#[test]
fn a_killed_full_gate_never_runs_beside_its_target_in_a_fresh_scaffold() {
    let home = tempfile::tempdir().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("proj");
    std::fs::create_dir(&root).unwrap();
    own_repository::own_repository(&root);
    let init = run(&root, home.path(), &["init", "--yes", "--minimal"]);
    assert!(init.status.success(), "init: {}", stderr(&init));
    std::fs::write(root.join(".codeflow/test-config.json"), LONG_TARGET).unwrap();

    let (gate, rx, _stdout) = spawn(command(&root, home.path(), &["test", "--mode", "full"]));
    let mut gate = EndGate(gate);
    wait_for(&rx, "starting target 'long'");
    let pid = wait_for_target_pid(&mut gate.0, &rx, &root.join("pid.txt"));
    let mut target = EndTarget(Some(pid));
    assert!(still_runs(pid), "the target runs under its gate");
    if cfg!(unix) {
        // The gate records the target's group just after it starts, and
        // the target can write its pid first: wait for the record before
        // the kill, or the kill can land between the two.
        let record = home.path().join("locks/full-gate-1.record");
        let recorded = (0..400).any(|_| {
            let text = std::fs::read_to_string(&record).unwrap_or_default();
            let found = text.lines().any(|line| line == format!("group={pid}"));
            if !found {
                std::thread::sleep(Duration::from_millis(25));
            }
            found
        });
        assert!(recorded, "the gate recorded the target's group");
    }
    gate.0.kill().unwrap();
    gate.0.wait().unwrap();

    let other = repo(QUICK_PASS);
    if cfg!(unix) {
        // The target outlives its gate; a second gate runs beside it and
        // counts it as a heavy run on the host (TSK-1145).
        assert!(still_runs(pid), "the target outlived its gate");
        let beside = run(other.path(), home.path(), &["test", "--mode", "full"]);
        let err = stderr(&beside);
        assert_eq!(beside.status.code(), Some(0), "{err}");
        assert!(home.path().join("locks/full-gate-2.lock").exists(), "{err}");
        Command::new("kill")
            .args(["-KILL", "--", &format!("-{pid}")])
            .status()
            .unwrap();
    }
    // Windows: the killed gate took its target's tree with it. Unix: the
    // group was just stopped. Either way it ends.
    let gone = (0..200).any(|_| {
        let alive = still_runs(pid);
        if alive {
            std::thread::sleep(Duration::from_millis(50));
        }
        !alive
    });
    assert!(gone, "the target ended");
    target.0 = None;

    // The next full gate takes the lock, from the scaffold and elsewhere.
    std::fs::write(root.join(".codeflow/test-config.json"), QUICK_PASS).unwrap();
    for dir in [root.as_path(), other.path()] {
        let after = run(dir, home.path(), &["test", "--mode", "full"]);
        let err = stderr(&after);
        assert_eq!(after.status.code(), Some(0), "{err}");
        assert!(err.contains("starting target 'pass'"), "{err}");
    }
}

#[test]
fn a_stale_lock_from_a_dead_gate_is_reclaimed() {
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(home.path().join("locks")).unwrap();
    std::fs::write(
        home.path().join("locks/full-gate-1.record"),
        "pid=999999\nstarted=1\ndir=/gone\n",
    )
    .unwrap();
    let dir = repo(QUICK_PASS);
    let output = run(dir.path(), home.path(), &["test"]);
    let err = stderr(&output);
    assert_eq!(output.status.code(), Some(0), "{err}");
    assert!(
        err.contains("reclaimed a stale gate lock")
            && err.contains("pid 999999 in an unknown directory"),
        "{err}"
    );
}

const CARGO_TARGET: &str = r#"{"schema_version": "1.0", "targets": [
  {"name": "rust", "runner": "custom", "modes": {"full": {"command": "cargo --version"},
   "quick": {"command": "cargo --version"}}}
]}"#;

#[test]
fn a_cargo_target_dir_outside_the_worktree_warns_and_runs() {
    let dir = repo(CARGO_TARGET);
    let home = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    for mode in ["full", "quick"] {
        let warned = command(dir.path(), home.path(), &["test", "--mode", mode])
            .env("CARGO_TARGET_DIR", elsewhere.path())
            .output()
            .unwrap();
        let err = stderr(&warned);
        assert_eq!(warned.status.code(), Some(0), "{mode}: {err}");
        assert!(
            err.contains("codeflow test: warning: CARGO_TARGET_DIR="),
            "{err}"
        );
        assert!(err.contains("in parallel"), "{err}");
        assert!(
            err.contains("starting target 'rust'"),
            "the gate still ran: {err}"
        );
    }

    let inside = command(dir.path(), home.path(), &["test"])
        .env("CARGO_TARGET_DIR", dir.path().join("target"))
        .output()
        .unwrap();
    assert_eq!(inside.status.code(), Some(0), "{}", stderr(&inside));
    assert!(!stderr(&inside).contains("warning: CARGO_TARGET_DIR"));

    // A gate that runs no cargo does not warn.
    let no_cargo = repo(QUICK_PASS);
    let other = command(no_cargo.path(), home.path(), &["test"])
        .env("CARGO_TARGET_DIR", elsewhere.path())
        .output()
        .unwrap();
    assert_eq!(other.status.code(), Some(0), "{}", stderr(&other));
    assert!(!stderr(&other).contains("warning: CARGO_TARGET_DIR"));
}

#[cfg(unix)]
#[test]
fn prerequisite_failure_never_starts_its_consumer() {
    let dir = repo(
        r#"{"schema_version":"1.0","execution":{"parallel":true,"max_parallel":2},"targets":[
      {"name":"producer","runner":"custom","modes":{"full":{"command":"exit 1"}}},
      {"name":"consumer","runner":"custom","requires":["producer"],"modes":{"full":{"command":"touch consumed"}}}] }"#,
    );
    let home = tempfile::tempdir().unwrap();
    let output = run(dir.path(), home.path(), &["test", "--all"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("not run: prerequisite failed"),
        "{}",
        stderr(&output)
    );
    assert!(!dir.path().join("consumed").exists());
}

/// TSK-1305 AC-1 and AC-2 (issue 546): the run record a hosted gate
/// publishes lists every target it was given in `outcomes`, with its state
/// and duration: the passing one, the failing one, the one never run behind
/// it and the one skipped in CI. The passing target's captured output is in
/// the record too, which the job log never shows.
#[cfg(unix)]
#[test]
fn the_run_record_lists_every_targets_outcome_and_a_passing_targets_output() {
    let dir = repo(
        r#"{"schema_version":"1.0","targets":[
      {"name":"probe","runner":"custom","modes":{"full":{"command":"echo probe: cpus=4"}}},
      {"name":"broken","runner":"custom","modes":{"full":{"command":"exit 3"}}},
      {"name":"after-broken","runner":"custom","requires":["broken"],"modes":{"full":{"command":"true"}}},
      {"name":"local-only","runner":"custom","ci_skip":true,"ci_skip_reason":"needs a local device","modes":{"full":{"command":"true"}}}] }"#,
    );
    std::fs::write(dir.path().join(".gitignore"), "target/\n").unwrap();
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-qm", "test: fixture"]);
    let home = tempfile::tempdir().unwrap();
    let output = command(
        dir.path(),
        home.path(),
        &["test", "--mode", "full", "--all"],
    )
    .env("CI", "true")
    .output()
    .unwrap();
    let err = stderr(&output);
    assert_eq!(output.status.code(), Some(1), "{err}");
    // The record the hosted workflow uploads: target/codeflow-gate/<run id>/run.json.
    let artifact = err
        .lines()
        .find_map(|line| line.strip_prefix("[codeflow test] artifact: "))
        .unwrap();
    assert!(artifact.contains("/target/codeflow-gate/"), "{artifact}");
    assert!(artifact.ends_with("/run.json"), "{artifact}");
    let raw: serde_json::Value = serde_json::from_slice(&std::fs::read(artifact).unwrap()).unwrap();
    let outcomes = raw["outcomes"].as_array().expect("outcomes is a list");
    let state = |name: &str| {
        let entry = outcomes
            .iter()
            .find(|entry| entry["name"] == name)
            .unwrap_or_else(|| panic!("{name} is missing from {raw}"));
        assert!(entry["duration_ms"].is_u64(), "{entry}");
        entry["state"].as_str().unwrap().to_owned()
    };
    assert_eq!(state("probe"), "passed");
    assert_eq!(state("broken"), "failed");
    assert_eq!(state("after-broken"), "not_run");
    assert_eq!(state("local-only"), "skipped_in_ci");
    assert_eq!(outcomes.len(), 4, "{raw}");
    let skipped = outcomes
        .iter()
        .find(|entry| entry["name"] == "local-only")
        .unwrap();
    assert_eq!(skipped["reason"], "needs a local device");
    let probe = raw["results"]
        .as_array()
        .unwrap()
        .iter()
        .find(|result| result["name"] == "probe")
        .unwrap();
    assert!(
        probe["stdout"].as_str().unwrap().contains("probe: cpus=4"),
        "{probe}"
    );
}

#[cfg(unix)]
#[test]
fn delayed_producer_precedes_consumer_and_evidence_survives_cleanup() {
    let dir = repo(
        r#"{"schema_version":"1.0","execution":{"parallel":true,"max_parallel":2},"targets":[
      {"name":"consumer","runner":"custom","requires":["producer"],"modes":{"full":{"command":"test -f generated"}}},
      {"name":"producer","runner":"custom","outputs":["generated"],"exclusive":true,"modes":{"full":{"command":"sleep 0.1; touch generated"}}}] }"#,
    );
    let home = tempfile::tempdir().unwrap();
    let output = run(dir.path(), home.path(), &["test", "--all"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let artifact = stderr(&output)
        .lines()
        .find_map(|line| line.strip_prefix("[codeflow test] durable artifact: "))
        .unwrap()
        .to_owned();
    let raw: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&artifact).unwrap()).unwrap();
    assert_eq!(raw["passed"], true);
    assert!(!raw["revision"].as_str().unwrap().is_empty());
    assert!(!raw["tree"].as_str().unwrap().is_empty());
    drop(dir);
    assert!(Path::new(&artifact).exists());
}

#[cfg(unix)]
#[test]
fn producer_changing_tracked_bytes_refuses_candidate() {
    let dir = repo(
        r#"{"schema_version":"1.0","targets":[
      {"name":"producer","runner":"custom","outputs":["README.md"],"modes":{"full":{"command":"echo changed > README.md"}}},
      {"name":"consumer","runner":"custom","requires":["producer"],"modes":{"full":{"command":"touch consumed"}}}] }"#,
    );
    let home = tempfile::tempdir().unwrap();
    let output = run(dir.path(), home.path(), &["test"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("generation changed the candidate"),
        "{}",
        stderr(&output)
    );
    assert!(!dir.path().join("consumed").exists());
}

/// TSK-1554: a producer that rewrites a tracked file with identical bytes
/// under another umask (0644 to 0600 under 077, 0600 to 0644 under 022)
/// changes only permission bits Git does not track, so the candidate keeps
/// its generation check. Each case sets and checks the starting mode, so the
/// harness umask cannot make it pass without a transition.
#[cfg(unix)]
#[test]
fn producer_rewriting_identical_bytes_under_another_umask_keeps_candidate() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o7777;
    for (start, umask, end) in [(0o644, "077", 0o600), (0o600, "022", 0o644)] {
        let dir = repo(&format!(
            r#"{{"schema_version":"1.0","targets":[
      {{"name":"producer","runner":"custom","outputs":["README.md"],"modes":{{"full":{{"command":"umask {umask} && cat README.md > copied && mv copied README.md"}}}}}}] }}"#
        ));
        let readme = dir.path().join("README.md");
        std::fs::set_permissions(&readme, std::fs::Permissions::from_mode(start)).unwrap();
        assert_eq!(mode(&readme), start, "starting mode");
        let home = tempfile::tempdir().unwrap();
        let output = run(dir.path(), home.path(), &["test"]);
        assert!(
            !stderr(&output).contains("generation changed the candidate"),
            "{start:o} to {end:o}: {}",
            stderr(&output)
        );
        assert!(
            output.status.success(),
            "{start:o} to {end:o}: {}",
            stderr(&output)
        );
        assert_eq!(mode(&readme), end, "the producer rewrote README.md");
    }
}

/// TSK-1554: a producer that removes a tracked path from the index fails its
/// own generation check, so its consumer never runs.
#[cfg(unix)]
#[test]
fn producer_removing_a_tracked_path_from_the_index_refuses_candidate() {
    let dir = repo(
        r#"{"schema_version":"1.0","targets":[
      {"name":"producer","runner":"custom","outputs":["README.md"],"modes":{"full":{"command":"git rm -q --cached README.md"}}},
      {"name":"consumer","runner":"custom","requires":["producer"],"modes":{"full":{"command":"touch consumed"}}}] }"#,
    );
    let home = tempfile::tempdir().unwrap();
    let output = run(dir.path(), home.path(), &["test"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("generation changed the candidate: README.md"),
        "{}",
        stderr(&output)
    );
    assert!(
        !dir.path().join("consumed").exists(),
        "the consumer ran after the producer removed an index path"
    );
}

/// TSK-1554: the executable bit is tracked, so a producer that sets it on a
/// tracked file still changes the candidate and names the path.
#[cfg(unix)]
#[test]
fn producer_setting_the_executable_bit_refuses_candidate() {
    let dir = repo(
        r#"{"schema_version":"1.0","targets":[
      {"name":"producer","runner":"custom","outputs":["README.md"],"modes":{"full":{"command":"chmod u+x README.md"}}}] }"#,
    );
    let home = tempfile::tempdir().unwrap();
    let output = run(dir.path(), home.path(), &["test"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("generation changed the candidate: README.md"),
        "{}",
        stderr(&output)
    );
}

#[cfg(unix)]
#[test]
fn unavailable_gate_lock_refuses_before_start() {
    let dir = repo(TWO_SLEEPERS);
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("locks"), "blocked").unwrap();
    let output = run(dir.path(), home.path(), &["test"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("gate lock unavailable"),
        "{}",
        stderr(&output)
    );
    // TSK-216 AC-2: the refusal points at the check that names the fix.
    assert!(
        stderr(&output).contains("codeflow doctor --check permissions"),
        "{}",
        stderr(&output)
    );
    assert!(!stderr(&output).contains("starting target"));
}

#[cfg(unix)]
fn selection_repo() -> (tempfile::TempDir, tempfile::TempDir, String) {
    let dir = repo(
        r#"{"schema_version":"1.0","execution":{"parallel":true,"max_parallel":2,"run_everything":["crates/**","assets/**","Cargo.*",".codeflow/**"]},"targets":[
      {"name":"producer","runner":"custom","narrow":["crates/**"],"modes":{"full":{"command":"echo producer >> runs"}}},
      {"name":"docs","runner":"custom","requires":["producer"],"narrow":["docs/**"],"modes":{"full":{"command":"echo docs >> runs"}}},
      {"name":"present","runner":"custom","narrow":["crates/**"],"modes":{"full":{"command":"echo present >> runs"}}},
      {"name":"release","runner":"custom","narrow":["scripts/**"],"modes":{"full":{"command":"echo release >> runs"}}}] }"#,
    );
    let path = dir.path().join(".codeflow/test-config.json");
    let mut config: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    for target in config["targets"].as_array_mut().unwrap() {
        target["input_class"] = serde_json::json!("content");
        target["evidence"] = serde_json::json!({"tools":{},"environment":{},"environment_complete":true,"membership":[],"covers_modes":["quick"]});
    }
    config["targets"][0]["outputs"] = serde_json::json!(["target/producer"]);
    config["targets"][0]["modes"]["full"]["command"] =
        serde_json::json!("echo producer >> runs; echo produced > target/producer");
    for target in config["targets"].as_array_mut().unwrap() {
        target["modes"]["quick"] = target["modes"]["full"].clone();
    }
    std::fs::write(path, serde_json::to_vec(&config).unwrap()).unwrap();
    for folder in ["crates", "scripts"] {
        std::fs::create_dir_all(dir.path().join(folder)).unwrap();
        std::fs::write(dir.path().join(folder).join("input"), "base").unwrap();
    }
    std::fs::create_dir_all(dir.path().join("docs")).unwrap();
    std::fs::write(dir.path().join("docs/guide.md"), "base\n").unwrap();
    std::fs::write(dir.path().join(".gitignore"), "target/\nruns\n").unwrap();
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-qm", "test: selection base"]);
    let base = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    let base = String::from_utf8(base.stdout).unwrap().trim().to_owned();
    let home = tempfile::tempdir().unwrap();
    git(dir.path(), &["branch", "fixture-base"]);
    let output = evidence::run(
        dir.path(),
        home.path(),
        &["integrate", "main", "--into", "fixture-base"],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    let err = stderr(&output);
    let artifact = err
        .lines()
        .find_map(|line| line.strip_prefix("[codeflow test] durable artifact: "))
        .unwrap();
    let raw: serde_json::Value = serde_json::from_slice(&std::fs::read(artifact).unwrap()).unwrap();
    assert_eq!(raw["clean"], true, "{raw}");
    assert_eq!(raw["complete"], true, "{raw}");
    std::fs::remove_file(dir.path().join("runs")).unwrap();
    (dir, home, base)
}

/// TSK-1044 AC-3: a green full record of the base used to narrow this run
/// to `producer` and `docs`, skipping `present` and `release`. No record
/// earns that credit now, so every target runs.
#[cfg(unix)]
#[test]
fn a_green_base_record_no_longer_narrows_a_since_run() {
    let (dir, home, base) = selection_repo();
    std::fs::write(dir.path().join("docs/guide.md"), "changed\n").unwrap();
    let output = evidence::run(
        dir.path(),
        home.path(),
        &["test", "--mode", "quick", "--since", &base],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    let runs = std::fs::read_to_string(dir.path().join("runs")).unwrap();
    for target in ["producer", "docs", "present", "release"] {
        assert!(runs.lines().any(|line| line == target), "{runs}");
    }
    assert!(!stderr(&output).contains("skipped "), "{}", stderr(&output));
    let isolated = tempfile::tempdir().unwrap();
    let output = evidence::run(dir.path(), isolated.path(), &["test", "--all"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(stderr(&output).contains("selected present"));
}

#[cfg(unix)]
#[test]
fn selection_runs_everything_for_shared_unmatched_rename_deletion_and_unproven_base() {
    for case in [
        "core",
        "asset",
        "new",
        "rename",
        "delete",
        "unknown-base",
        "config",
    ] {
        let (dir, home, base) = selection_repo();
        let mut comparison = base.clone();
        match case {
            "core" | "asset" => {
                let folder = if case == "core" { "crates" } else { "assets" };
                std::fs::create_dir_all(dir.path().join(folder)).unwrap();
                std::fs::write(dir.path().join(folder).join("new.rs"), "input").unwrap();
            }
            "new" => {
                std::fs::write(dir.path().join("unmatched-new-file"), "input").unwrap();
            }
            "rename" => {
                git(dir.path(), &["mv", "docs/guide.md", "docs/renamed.md"]);
            }
            "delete" => {
                std::fs::remove_file(dir.path().join("docs/guide.md")).unwrap();
            }
            "unknown-base" => {
                comparison = "unknown".into();
            }
            "config" => {
                let path = dir.path().join(".codeflow/test-config.json");
                let mut config: serde_json::Value =
                    serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
                config["execution"]["max_parallel"] = 1.into();
                for target in config["targets"].as_array_mut().unwrap() {
                    target["modes"]["quick"] = target["modes"]["full"].clone();
                }
                std::fs::write(path, serde_json::to_vec(&config).unwrap()).unwrap();
            }
            _ => unreachable!(),
        }
        let output = evidence::run(
            dir.path(),
            home.path(),
            &["test", "--mode", "quick", "--since", &comparison],
        );
        assert!(output.status.success(), "{case}: {}", stderr(&output));
        let runs = std::fs::read_to_string(dir.path().join("runs")).unwrap();
        for target in ["producer", "docs", "present", "release"] {
            assert!(runs.lines().any(|line| line == target), "{case}: {runs}");
        }
    }
}

#[test]
fn every_tracked_path_is_classified_by_the_conservative_partition() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap();
    let config: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.join(".codeflow/test-config.json")).unwrap())
            .unwrap();
    let mut patterns: Vec<String> = config["execution"]["run_everything"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p.as_str().unwrap().to_owned())
        .collect();
    for target in config["targets"].as_array().unwrap() {
        if let Some(narrow) = target["narrow"].as_array() {
            patterns.extend(narrow.iter().map(|p| p.as_str().unwrap().to_owned()));
        }
    }
    let output = Command::new("git")
        .args(["ls-files", "-z"])
        .current_dir(root)
        .output()
        .unwrap();
    let paths = String::from_utf8(output.stdout).unwrap();
    let unclassified: Vec<_> = paths
        .split('\0')
        .filter(|p| !p.is_empty())
        .filter(|p| !codeflow_core::testing::gate::inputs_match(&patterns, p))
        .collect();
    assert!(unclassified.is_empty(), "unclassified: {unclassified:?}");
}

#[cfg(unix)]
#[test]
fn parallel_execution_honors_its_bound_and_exclusive_targets_run_alone() {
    let bounded = r#"{"schema_version":"1.0","execution":{"parallel":true,"max_parallel":2},"targets":[
      {"name":"a","runner":"custom","modes":{"full":{"command":"if mkdir slot1 2>/dev/null; then sleep 0.3; rmdir slot1; else mkdir slot2 && sleep 0.3 && rmdir slot2; fi"}}},
      {"name":"b","runner":"custom","modes":{"full":{"command":"if mkdir slot1 2>/dev/null; then sleep 0.3; rmdir slot1; else mkdir slot2 && sleep 0.3 && rmdir slot2; fi"}}},
      {"name":"c","runner":"custom","modes":{"full":{"command":"if mkdir slot1 2>/dev/null; then sleep 0.3; rmdir slot1; else mkdir slot2 && sleep 0.3 && rmdir slot2; fi"}}}] }"#;
    let dir = repo(bounded);
    let home = tempfile::tempdir().unwrap();
    let output = run(dir.path(), home.path(), &["test"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let exclusive = bounded.replace("\"name\":\"b\",", "\"name\":\"b\",\"exclusive\":true,")
        .replace("if mkdir slot1 2>/dev/null; then sleep 0.3; rmdir slot1; else mkdir slot2 && sleep 0.3 && rmdir slot2; fi", "mkdir active && sleep 0.1 && rmdir active");
    let dir = repo(&exclusive);
    let output = run(dir.path(), home.path(), &["test"]);
    assert!(output.status.success(), "{}", stderr(&output));
}

#[cfg(unix)]
#[test]
fn unwritable_temporary_storage_refuses_before_targets_start() {
    let dir = repo(
        r#"{"schema_version":"1.0","targets":[{"name":"unit","runner":"custom","modes":{"full":{"command":"touch started"}}}]}"#,
    );
    let home = tempfile::tempdir().unwrap();
    let blocked = dir.path().join("not-a-directory");
    std::fs::write(&blocked, "blocked").unwrap();
    let output = command(dir.path(), home.path(), &["test"])
        .env("TMPDIR", &blocked)
        .env("TMP", &blocked)
        .env("TEMP", &blocked)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("temporary directory is not writable in this sandbox"),
        "{}",
        stderr(&output)
    );
    assert!(!dir.path().join("started").exists());
}

#[cfg(unix)]
#[test]
fn coordinator_sets_absolute_binary_paths_from_the_declared_output() {
    let dir = repo(
        r#"{"schema_version":"1.0","targets":[
      {"name":"codeflow-bin","runner":"custom","outputs":["target/debug/codeflow"],"modes":{"full":{"command":"mkdir -p target/debug; touch target/debug/codeflow"}}},
      {"name":"consumer","runner":"custom","requires":["codeflow-bin"],"env":{"CODEFLOW_BIN":"wrong","CF_PRESENT_CODEFLOW":"wrong"},"modes":{"full":{"command":"test \"$CODEFLOW_BIN\" = \"$PWD/target/debug/codeflow\" && test \"$CF_PRESENT_CODEFLOW\" = \"$CODEFLOW_BIN\""}}}] }"#,
    );
    let home = tempfile::tempdir().unwrap();
    let output = run(dir.path(), home.path(), &["test"]);
    assert!(output.status.success(), "{}", stderr(&output));
}

#[cfg(unix)]
#[test]
fn evidence_records_the_resolved_tool_path_and_version() {
    let dir = repo(CARGO_TARGET);
    let home = tempfile::tempdir().unwrap();
    let output = run(dir.path(), home.path(), &["test"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let err = stderr(&output);
    let artifact = err
        .lines()
        .find_map(|line| line.strip_prefix("[codeflow test] artifact: "))
        .unwrap();
    let raw: serde_json::Value = serde_json::from_slice(&std::fs::read(artifact).unwrap()).unwrap();
    let cargo = raw["tools"]["cargo"].as_str().unwrap();
    assert!(
        cargo.starts_with('/'),
        "resolved absolute tool path: {cargo}"
    );
    assert!(cargo.contains("cargo "), "tool version: {cargo}");
}

/// TSK-184 AC-5 (Astra's A184-2): a target CI skips is still owed locally.
/// The CI run's artifact is not complete, so a local `--since` run does not
/// take it as a green base for that target and runs it.
#[cfg(unix)]
#[test]
fn a_ci_skipped_target_is_never_proved_by_the_ci_run() {
    let dir = repo(
        r#"{"schema_version":"1.0","execution":{"parallel":true,"max_parallel":2},"targets":[
      {"name":"always","runner":"custom","modes":{"full":{"command":"echo control"}}},
      {"name":"local-required","runner":"custom","ci_skip":true,"ci_skip_reason":"local hardware check","narrow":["src/**"],"modes":{"full":{"command":"exit 19"}}}] }"#,
    );
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("src/input.txt"), "unchanged\n").unwrap();
    std::fs::write(dir.path().join(".gitignore"), "target/\n").unwrap();
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-qm", "test: fixture"]);
    let base = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    let base = String::from_utf8(base.stdout).unwrap().trim().to_owned();
    let home = tempfile::tempdir().unwrap();

    // CI: the skipped target is omitted, and the artifact says so.
    let output = command(
        dir.path(),
        home.path(),
        &["test", "--mode", "full", "--all"],
    )
    .env("CI", "true")
    .output()
    .unwrap();
    let err = stderr(&output);
    assert!(output.status.success(), "{err}");
    assert!(err.contains("still owed locally: local-required"), "{err}");
    let artifact = err
        .lines()
        .find_map(|line| line.strip_prefix("[codeflow test] durable artifact: "))
        .unwrap();
    let raw: serde_json::Value = serde_json::from_slice(&std::fs::read(artifact).unwrap()).unwrap();
    assert_eq!(raw["complete"], false, "{raw}");
    assert_eq!(
        raw["ci_skipped"],
        serde_json::json!(["local-required"]),
        "{raw}"
    );

    // Local: the CI run is no green base, so the owed target runs and fails.
    let output = run(
        dir.path(),
        home.path(),
        &["test", "--mode", "full", "--since", &base],
    );
    let err = stderr(&output);
    assert_eq!(output.status.code(), Some(1), "{err}");
    assert!(!err.contains("skipped local-required"), "{err}");
}

/// TSK-203 AC-4: `--only` runs the named targets and their prerequisites,
/// skips and names the rest, and records the run as not complete, so a
/// split gate is judged by all of its parts together and no part alone
/// can serve as a green base.
#[cfg(unix)]
#[test]
fn only_runs_the_named_targets_with_prerequisites_and_is_never_complete() {
    let (dir, home, _) = selection_repo();
    let output = run(
        dir.path(),
        home.path(),
        &[
            "test",
            "--mode",
            "full",
            "--strict",
            "--all",
            "--only",
            "docs,release",
        ],
    );
    let err = stderr(&output);
    assert!(output.status.success(), "{err}");
    assert!(String::from_utf8_lossy(&output.stdout)
        .contains("executed 3; skipped 0; not full-gate evidence"));
    let runs = std::fs::read_to_string(dir.path().join("runs")).unwrap();
    let mut ran: Vec<&str> = runs.lines().collect();
    ran.sort_unstable();
    assert_eq!(ran, ["docs", "producer", "release"], "{err}");
    assert!(
        err.contains("excluded present: --only: the named targets and their prerequisites"),
        "{err}"
    );
    let artifact = err
        .lines()
        .find_map(|line| line.strip_prefix("[codeflow test] durable artifact: "))
        .unwrap();
    let raw: serde_json::Value = serde_json::from_slice(&std::fs::read(artifact).unwrap()).unwrap();
    assert_eq!(raw["complete"], false, "{raw}");
    assert_eq!(raw["selection"]["skipped"], serde_json::json!([]));
    assert_eq!(raw["passed"], true, "{raw}");

    // A limited run is never complete evidence, even when its names cover
    // every target: only a run without `--only` stands for the whole gate.
    std::fs::remove_file(dir.path().join("runs")).unwrap();
    let output = run(
        dir.path(),
        home.path(),
        &[
            "test",
            "--only",
            "docs",
            "--only",
            "present,release,producer",
        ],
    );
    let err = stderr(&output);
    assert!(output.status.success(), "{err}");
    let artifact = err
        .lines()
        .find_map(|line| line.strip_prefix("[codeflow test] durable artifact: "))
        .unwrap();
    let raw: serde_json::Value = serde_json::from_slice(&std::fs::read(artifact).unwrap()).unwrap();
    assert_eq!(raw["complete"], false, "{raw}");
    assert_eq!(raw["passed"], true, "{raw}");

    // The same targets run without `--only` are the whole gate.
    let output = run(dir.path(), home.path(), &["test"]);
    let err = stderr(&output);
    assert!(output.status.success(), "{err}");
    let artifact = err
        .lines()
        .find_map(|line| line.strip_prefix("[codeflow test] durable artifact: "))
        .unwrap();
    let raw: serde_json::Value = serde_json::from_slice(&std::fs::read(artifact).unwrap()).unwrap();
    assert_eq!(raw["complete"], true, "{raw}");
}

/// TSK-203 AC-4: a name that is not an enabled target of the mode is
/// refused before any target starts, so a typo cannot shrink a CI part.
#[test]
fn only_refuses_an_unknown_or_disabled_name_before_any_target_starts() {
    let dir = repo(
        r#"{"schema_version":"1.0","targets":[
      {"name":"unit","runner":"custom","modes":{"full":{"command":"echo unit > started"}}},
      {"name":"off","runner":"custom","enabled":false,"modes":{"full":{"command":"echo off > started"}}},
      {"name":"light","runner":"custom","modes":{"quick":{"command":"echo light > started"}}}]}"#,
    );
    let home = tempfile::tempdir().unwrap();
    for name in ["unti", "off", "light"] {
        let output = run(
            dir.path(),
            home.path(),
            &["test", "--only", &format!("unit,{name}")],
        );
        let err = stderr(&output);
        assert_eq!(output.status.code(), Some(1), "{name}: {err}");
        assert!(
            err.contains(&format!(
                "--only names {name}, which is no enabled target with a full mode"
            )),
            "{name}: {err}"
        );
        assert!(!err.contains("starting target"), "{name}: {err}");
        assert!(!dir.path().join("started").exists(), "{name}");
    }
    let output = run(
        dir.path(),
        home.path(),
        &["test", "--only", "unit", "--since", "HEAD"],
    );
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("cannot be used with"),
        "{}",
        stderr(&output)
    );
}

/// Issue 79: a path in the git index that is not valid UTF-8 stopped the gate
/// at its snapshot of tracked files, so `codeflow test` failed in any project
/// with such a file name. The entry is added to the index only, so the test
/// also runs on file systems that refuse the name.
#[cfg(unix)]
#[test]
fn a_tracked_path_that_is_not_utf8_does_not_stop_the_gate() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let dir = repo(
        r#"{"schema_version":"1.0","targets":[
      {"name":"all","runner":"custom","narrow":["docs/**"],"modes":{"full":{"command":"true"}}}]}"#,
    );
    let blob = Command::new("git")
        .args(["hash-object", "-w", "--stdin"])
        .current_dir(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .and_then(|mut child| {
            use std::io::Write as _;
            child.stdin.take().unwrap().write_all(b"data")?;
            child.wait_with_output()
        })
        .unwrap();
    let blob = String::from_utf8(blob.stdout).unwrap().trim().to_owned();
    let entry = [
        b"100644,".as_slice(),
        blob.as_bytes(),
        b",caf\xe9.txt".as_slice(),
    ]
    .concat();
    let update = Command::new("git")
        .args(["update-index", "--add", "--cacheinfo"])
        .arg(OsStr::from_bytes(&entry))
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(update.status.success(), "{}", stderr(&update));
    let home = tempfile::tempdir().unwrap();
    let output = run(dir.path(), home.path(), &["test"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(String::from_utf8_lossy(&output.stdout).contains("test gate: ok Passed"));
}

/// A target that runs until a `release` file appears, on every platform.
fn held_until_released_anywhere(mode: &str) -> tempfile::TempDir {
    let command = if cfg!(windows) {
        r#"powershell -NoProfile -NonInteractive -Command \"while (-not (Test-Path release)) { Start-Sleep -Milliseconds 50 }\""#
    } else {
        "while ! test -f release; do sleep 0.01; done"
    };
    repo(&format!(
        r#"{{"schema_version":"1.0","targets":[{{"name":"holder","runner":"custom","timeout_seconds":120,"modes":{{"{mode}":{{"command":"{command}"}}}}}}]}}"#
    ))
}

/// TSK-1021 AC-1 (journey), on Linux, macOS and Windows: the built binary
/// takes a slot only after the slot path's file and the locked handle
/// compare equal by `FileIdentity`; a second gate takes the next slot beside
/// the holder (TSK-1145), and once the holder ends the next gate runs.
#[test]
fn a_gate_takes_a_slot_through_the_identity_check_beside_a_contender() {
    let home = tempfile::tempdir().unwrap();
    let repo = held_until_released_anywhere("essential");
    let (mut holder, rx, _stdout) = spawn(command(
        repo.path(),
        home.path(),
        &["test", "--mode", "essential"],
    ));
    wait_for(&rx, "starting target 'holder'");
    let other = crate::repo(QUICK_PASS);
    let contender = run(other.path(), home.path(), &["test"]);
    let error = stderr(&contender);
    assert_eq!(contender.status.code(), Some(0), "{error}");
    assert!(
        home.path().join("locks/full-gate-2.lock").exists(),
        "{error}"
    );
    std::fs::write(repo.path().join("release"), "").unwrap();
    assert!(holder.wait().unwrap().success(), "the holder's gate passes");
    let next = run(repo.path(), home.path(), &["test", "--mode", "essential"]);
    assert!(next.status.success(), "{}", stderr(&next));
    assert!(String::from_utf8_lossy(&next.stdout).contains("test gate: ok Passed"));
}

#[cfg(unix)]
fn held_until_released(mode: &str) -> tempfile::TempDir {
    repo(&format!(
        r#"{{"schema_version":"1.0","targets":[{{"name":"holder","runner":"custom","timeout_seconds":60,"modes":{{"{mode}":{{"command":"while ! test -f release; do sleep 0.01; done"}}}}}}]}}"#
    ))
}

#[cfg(unix)]
#[test]
fn essential_and_full_run_together_in_every_mode_pair_across_worktrees_and_repositories() {
    for holder in ["essential", "full"] {
        let home = tempfile::tempdir().unwrap();
        let first = held_until_released(holder);
        let other = repo(QUICK_PASS);
        let linked = first.path().join("linked");
        git(
            first.path(),
            &["worktree", "add", "--detach", linked.to_str().unwrap()],
        );
        let (mut child, rx, _stdout) = spawn(command(
            first.path(),
            home.path(),
            &["test", "--mode", holder],
        ));
        wait_for(&rx, "starting target 'holder'");
        for contender in ["essential", "full"] {
            for directory in [other.path(), linked.as_path()] {
                let config = directory.join(".codeflow/test-config.json");
                std::fs::create_dir_all(config.parent().unwrap()).unwrap();
                std::fs::write(&config, QUICK_PASS.replace("full", contender)).unwrap();
                let output = run(directory, home.path(), &["test", "--mode", contender]);
                let error = stderr(&output);
                assert_eq!(
                    output.status.code(),
                    Some(0),
                    "{holder}/{contender}: {error}"
                );
                assert!(error.contains("starting target 'pass'"), "{error}");
            }
        }
        assert!(child.try_wait().unwrap().is_none(), "the holder still runs");
        std::fs::write(first.path().join("release"), "done").unwrap();
        assert!(child.wait().unwrap().success());
    }
}

#[cfg(unix)]
#[test]
fn quick_runs_light_declared_and_fallback_heavy_targets_beside_a_gate() {
    for fallback in [false, true] {
        let home = tempfile::tempdir().unwrap();
        let first = held_until_released("full");
        let linked = first.path().join("linked");
        git(
            first.path(),
            &["worktree", "add", "--detach", linked.to_str().unwrap()],
        );
        let mode = if fallback { "essential" } else { "quick" };
        let declaration = if fallback { "" } else { "\"heavy\":true," };
        std::fs::create_dir_all(linked.join(".codeflow")).unwrap();
        std::fs::write(linked.join(".codeflow/test-config.json"), format!(r#"{{"schema_version":"1.0","execution":{{"parallel":true,"max_parallel":2}},"targets":[
          {{"name":"workspace-clippy","runner":"custom",{declaration}"modes":{{"{mode}":{{"command":"touch heavy-ran"}}}}}},
          {{"name":"light","timeout_seconds":60,"heavy":false,"runner":"custom","modes":{{"{mode}":{{"command":"touch light-ran"}}}}}}
        ]}}"#)).unwrap();
        let (mut child, rx, _stdout) = spawn(command(first.path(), home.path(), &["test"]));
        wait_for(&rx, "starting target 'holder'");
        let output = run(&linked, home.path(), &["test", "--mode", "quick"]);
        let error = stderr(&output);
        assert_eq!(output.status.code(), Some(0), "{error}");
        assert!(linked.join("light-ran").exists());
        assert!(linked.join("heavy-ran").exists(), "{error}");
        assert!(!error.contains("not run"), "{error}");
        std::fs::write(first.path().join("release"), "done").unwrap();
        assert!(child.wait().unwrap().success());
    }
}

#[cfg(unix)]
#[test]
fn reserve_runs_exact_arguments_beside_a_gate() {
    let home = tempfile::tempdir().unwrap();
    let first = held_until_released("full");
    let linked = first.path().join("linked");
    git(
        first.path(),
        &["worktree", "add", "--detach", linked.to_str().unwrap()],
    );
    let args = [
        "reserve",
        "--",
        "sh",
        "-c",
        "printf '%s' \"$1\" > result",
        "sh",
        "literal $value; spaces",
    ];
    let (mut child, rx, _stdout) = spawn(command(first.path(), home.path(), &["test"]));
    wait_for(&rx, "starting target 'holder'");
    let beside = run(&linked, home.path(), &args);
    assert!(beside.status.success(), "{}", stderr(&beside));
    assert_eq!(
        std::fs::read_to_string(linked.join("result")).unwrap(),
        "literal $value; spaces"
    );
    std::fs::write(first.path().join("release"), "done").unwrap();
    assert!(child.wait().unwrap().success());
}

#[cfg(unix)]
#[test]
fn concurrent_heavy_targets_share_the_configured_workers_while_light_work_runs() {
    let dir = repo(
        r#"{"schema_version":"1.0","execution":{"parallel":true,"max_parallel":3,"host_jobs":8,"worker_budget":8},"targets":[
      {"name":"a","timeout_seconds":60,"heavy":true,"runner":"custom","modes":{"quick":{"command":"echo $CARGO_BUILD_JOBS:$NEXTEST_TEST_THREADS:$RUST_TEST_THREADS:$CODEFLOW_ORACLE_WORKERS > a; while ! test -f b; do sleep 0.01; done; test -f light || sleep 0.2"}}},
      {"name":"b","timeout_seconds":60,"heavy":true,"runner":"custom","modes":{"quick":{"command":"echo $CARGO_BUILD_JOBS:$NEXTEST_TEST_THREADS:$RUST_TEST_THREADS:$CODEFLOW_ORACLE_WORKERS > b; while ! test -f a; do sleep 0.01; done; test -f light || sleep 0.2"}}},
      {"name":"light","timeout_seconds":60,"heavy":false,"runner":"custom","modes":{"quick":{"command":"touch light"}}}
    ]}"#,
    );
    let home = tempfile::tempdir().unwrap();
    let output = run(dir.path(), home.path(), &["test", "--mode", "quick"]);
    assert!(output.status.success(), "{}", stderr(&output));
    for name in ["a", "b"] {
        assert_eq!(
            std::fs::read_to_string(dir.path().join(name))
                .unwrap()
                .trim(),
            "4:4:1:4"
        );
    }
    assert!(dir.path().join("light").exists());
    assert!(stderr(&output).contains("workers for 'a': jobs=4"));
    assert!(stderr(&output).contains("workers for 'b': jobs=4"));
}

#[cfg(unix)]
#[test]
fn killing_heavy_quick_fallback_and_reservation_reaps_each_command_group() {
    use std::os::unix::process::CommandExt as _;
    for mode in ["reserve", "quick", "essential"] {
        let dir = repo(QUICK_PASS);
        let home = tempfile::tempdir().unwrap();
        let args = if mode == "reserve" {
            vec![
                "reserve",
                "--",
                "sh",
                "-c",
                "echo $$ > group; sleep 30 & wait",
            ]
        } else {
            let weight = if mode == "quick" {
                "\"heavy\":true,"
            } else {
                ""
            };
            std::fs::write(dir.path().join(".codeflow/test-config.json"), format!(r#"{{"schema_version":"1.0","targets":[{{"name":"heavy","runner":"custom",{weight}"modes":{{"{mode}":{{"command":"echo $$ > group; sleep 30 & wait"}}}}}}]}}"#)).unwrap();
            vec!["test", "--mode", "quick"]
        };
        let mut launch = command(dir.path(), home.path(), &args);
        launch.process_group(0);
        let (mut supervisor, rx, _stdout) = spawn(launch);
        wait_for(
            &rx,
            if mode == "reserve" {
                "[codeflow reserve] started process"
            } else {
                "supervising heavy target"
            },
        );
        let group = (0..3000)
            .find_map(|_| {
                let value = std::fs::read_to_string(dir.path().join("group"))
                    .unwrap_or_default()
                    .trim()
                    .parse::<u32>()
                    .ok();
                if value.is_none() {
                    std::thread::sleep(Duration::from_millis(20));
                }
                value
            })
            .expect("reserved command group");
        if mode == "quick" {
            assert!(Command::new("kill")
                .args(["-TERM", "--", &format!("-{}", supervisor.id())])
                .status()
                .unwrap()
                .success());
        } else {
            supervisor.kill().unwrap();
        }
        supervisor.wait().unwrap();
        let gone = (0..1200).any(|_| {
            let alive = Command::new("kill")
                .args(["-0", "--", &format!("-{group}")])
                .stderr(Stdio::null())
                .status()
                .unwrap()
                .success();
            if alive {
                std::thread::sleep(Duration::from_millis(50));
            }
            !alive
        });
        assert!(gone, "reserved group {group} survived its supervisor");
        let output = run(
            dir.path(),
            home.path(),
            &["reserve", "--", "sh", "-c", "exit 0"],
        );
        assert!(output.status.success(), "{}", stderr(&output));
    }
}

#[cfg(unix)]
#[test]
fn a_heavy_target_waits_for_its_requested_share_without_blocking_light_work() {
    let dir = repo(
        r#"{"schema_version":"1.0","execution":{"parallel":true,"max_parallel":3,"host_jobs":8,"worker_budget":8},"targets":[
      {"name":"first","timeout_seconds":60,"heavy":true,"workers":8,"runner":"custom","modes":{"quick":{"command":"test \"$CARGO_BUILD_JOBS\" = 8 && touch first-start && sleep 0.3 && touch first-done"}}},
      {"name":"second","timeout_seconds":60,"heavy":true,"workers":4,"runner":"custom","modes":{"quick":{"command":"test -f first-done && test \"$CARGO_BUILD_JOBS\" = 4"}}},
      {"name":"light","timeout_seconds":60,"heavy":false,"runner":"custom","modes":{"quick":{"command":"while ! test -f first-start; do sleep 0.01; done; test ! -f first-done"}}}
    ]}"#,
    );
    let home = tempfile::tempdir().unwrap();
    let output = run(dir.path(), home.path(), &["test", "--mode", "quick"]);
    assert!(output.status.success(), "{}", stderr(&output));
}

#[cfg(unix)]
#[test]
fn invalid_worker_budgets_refuse_before_starting_a_target() {
    for (execution, weight) in [
        (r#"{"worker_budget":0}"#, r#""heavy":true"#),
        (r#"{"worker_budget":8}"#, r#""heavy":true,"workers":9"#),
        (r#"{"worker_budget":8}"#, r#""heavy":false,"workers":1"#),
        ("{}", r#""heavy":true,"workers":1"#),
    ] {
        let dir = repo(&format!(
            r#"{{"schema_version":"1.0","execution":{execution},"targets":[{{"name":"invalid","runner":"custom",{weight},"modes":{{"quick":{{"command":"touch ran"}}}}}}]}}"#
        ));
        let home = tempfile::tempdir().unwrap();
        let output = run(dir.path(), home.path(), &["test", "--mode", "quick"]);
        assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
        assert!(!dir.path().join("ran").exists());
        assert!(stderr(&output).contains("worker_budget"));
    }
}

#[cfg(unix)]
#[test]
fn essential_refuses_an_unavailable_lock_directory_before_any_target() {
    let dir = repo(&QUICK_PASS.replace("full", "essential"));
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("locks"), "blocked").unwrap();
    let output = run(dir.path(), home.path(), &["test", "--mode", "essential"]);
    assert_eq!(output.status.code(), Some(1));
    let error = stderr(&output);
    assert!(error.contains("gate lock unavailable"), "{error}");
    assert!(
        error.contains("codeflow doctor --check permissions"),
        "{error}"
    );
    assert!(!error.contains("starting target"), "{error}");
}

/// TSK-1003: with an existing lock file in a lock folder `codeflow` cannot
/// write, the lock still opens read only, but the holder record cannot be
/// written. `reserve` refuses without running its command, and the
/// permissions doctor names the folder.
#[cfg(unix)]
#[test]
fn reserve_refuses_when_the_holder_record_cannot_be_written() {
    use std::os::unix::fs::PermissionsExt;
    let dir = repo(QUICK_PASS);
    let home = tempfile::tempdir().unwrap();
    let locks = home.path().join("locks");
    std::fs::create_dir(&locks).unwrap();
    std::fs::write(locks.join("full-gate.lock"), "").unwrap();
    std::fs::write(locks.join("full-gate-1.lock"), "").unwrap();
    std::fs::write(locks.join("host.lock"), "").unwrap();
    std::fs::set_permissions(&locks, std::fs::Permissions::from_mode(0o500)).unwrap();
    let reserved = run(
        dir.path(),
        home.path(),
        &["reserve", "--", "touch", "reserved-ran"],
    );
    let doctor = run(
        dir.path(),
        home.path(),
        &["doctor", "--check", "permissions"],
    );
    std::fs::set_permissions(&locks, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(reserved.status.code(), Some(1), "{}", stderr(&reserved));
    assert!(
        stderr(&reserved).contains("holder record cannot be written"),
        "{}",
        stderr(&reserved)
    );
    assert!(!dir.path().join("reserved-ran").exists(), "the command ran");
    let report = format!(
        "{}{}",
        String::from_utf8_lossy(&doctor.stdout),
        stderr(&doctor)
    );
    // A warning, as for every other unwritable gate folder.
    assert!(
        report.contains("! Warning  permissions:") && report.contains("locks: Permission denied"),
        "{report}"
    );
}

#[cfg(unix)]
#[test]
fn quick_default_class_controls_undeclared_targets_and_keeps_explicit_light_work() {
    for class in ["heavy", "light"] {
        let home = tempfile::tempdir().unwrap();
        let holder = held_until_released("full");
        let linked = holder.path().join("linked");
        git(
            holder.path(),
            &["worktree", "add", "--detach", linked.to_str().unwrap()],
        );
        std::fs::create_dir_all(linked.join(".codeflow")).unwrap();
        std::fs::write(linked.join(".codeflow/test-config.json"), format!(r#"{{"schema_version":"1.0","execution":{{"quick_default_class":"{class}","host_jobs":4,"worker_budget":4}},"targets":[
          {{"name":"undeclared","runner":"custom","modes":{{"quick":{{"command":"touch default-ran"}}}}}},
          {{"name":"light","runner":"custom","heavy":false,"modes":{{"quick":{{"command":"touch light-ran"}}}}}}
        ]}}"#)).unwrap();
        let (mut child, rx, _stdout) = spawn(command(holder.path(), home.path(), &["test"]));
        wait_for(&rx, "starting target 'holder'");
        let output = run(&linked, home.path(), &["test", "--mode", "quick"]);
        let error = stderr(&output);
        assert!(output.status.success(), "{error}");
        assert!(linked.join("light-ran").exists());
        assert!(linked.join("default-ran").exists());
        // Only heavy work takes a slot and counts the gate beside it.
        assert_eq!(
            error.contains("2 heavy runs share this host"),
            class == "heavy",
            "{error}"
        );
        std::fs::write(holder.path().join("release"), "done").unwrap();
        assert!(child.wait().unwrap().success());
    }
}

#[cfg(unix)]
#[test]
fn lock_status_reads_both_holder_records_without_running_or_changing_them() {
    let home = tempfile::tempdir().unwrap();
    let root = held_until_released("essential");
    let path = home.path().join("locks/full-gate-1.record");
    let empty = run(root.path(), home.path(), &["test", "--lock-status"]);
    assert!(empty.status.success(), "{}", stderr(&empty));
    assert!(String::from_utf8_lossy(&empty.stdout).contains("no recorded holder"));
    assert!(
        !home.path().join("locks").exists(),
        "status must not create lock directories"
    );
    assert!(!root.path().join(".git/codeflow").exists());
    let (mut child, rx, _stdout) = spawn(command(
        root.path(),
        home.path(),
        &["test", "--mode", "essential"],
    ));
    wait_for(&rx, "starting target 'holder'");
    let deadline = Instant::now() + Duration::from_secs(60);
    let before = loop {
        let record = std::fs::read_to_string(&path).unwrap();
        if record.contains("group=") {
            break record;
        }
        assert!(Instant::now() < deadline, "target group was not recorded");
        std::thread::sleep(Duration::from_millis(10));
    };
    let started = before
        .lines()
        .find_map(|line| line.strip_prefix("started="))
        .unwrap();
    let status = run(root.path(), home.path(), &["test", "--lock-status"]);
    assert!(status.status.success(), "{}", stderr(&status));
    let text = String::from_utf8_lossy(&status.stdout);
    // Slot 1 of both folders names the run, and the fence of both names it
    // as the last recorded holder (TSK-1256).
    assert_eq!(text.matches(": recorded holder:").count(), 2, "{text}");
    assert_eq!(
        text.matches(
            ": last recorded holder (may have ended; the slot lines show the recorded slots and target groups): "
        )
        .count(),
        2,
        "{text}"
    );
    for value in [
        format!("pid {}", child.id()),
        "essential mode".into(),
        root.path().display().to_string(),
        format!("started_unix={started}"),
    ] {
        assert!(text.contains(&value), "{text}");
    }
    assert!(!stderr(&status).contains("starting target"));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
    std::fs::write(root.path().join("release"), "done").unwrap();
    assert!(child.wait().unwrap().success());
    let after = run(root.path(), home.path(), &["test", "--lock-status"]);
    assert!(after.status.success());
    let after = String::from_utf8_lossy(&after.stdout);
    assert_eq!(
        after.matches("no recorded holder").count(),
        4,
        "the host lock and slot 1 of both folders: {after}"
    );
    // The fence record names the last admitted run, which has ended.
    assert_eq!(
        after
            .matches(": last recorded holder (may have ended")
            .count(),
        2,
        "{after}"
    );
}

#[cfg(unix)]
#[test]
fn reserve_keeps_the_calling_binary_for_git_hook_dispatch() {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().unwrap();
    let root = repo(r#"{"schema_version":"1.0","targets":[]}"#);
    let hook = root.path().join(".git/hooks/pre-commit");
    std::fs::write(
        &hook,
        "#!/bin/sh\nprintf '%s' \"$CODEFLOW_HOOK_BINARY\" > hook-binary\n",
    )
    .unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let output = command(
        root.path(),
        home.path(),
        &[
            "reserve",
            "--",
            "git",
            "commit",
            "--allow-empty",
            "-m",
            "test: dispatch",
        ],
    )
    .env("CODEFLOW_HOOK_BINARY", "unrelated-codeflow")
    .output()
    .unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    let expected = std::env::var_os("CODEFLOW_TEST_GATE_BIN")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_codeflow").into());
    assert_eq!(
        std::fs::read_to_string(root.path().join("hook-binary")).unwrap(),
        expected.to_str().unwrap()
    );
}

#[cfg(unix)]
#[test]
fn reserve_refuses_dangling_config_links_before_starting_the_command() {
    for ancestor in [false, true] {
        let home = tempfile::tempdir().unwrap();
        let root = repo(r#"{"schema_version":"1.0","targets":[]}"#);
        let path = if ancestor {
            root.path().join(".codeflow")
        } else {
            root.path().join(".codeflow/test-config.json")
        };
        if ancestor {
            std::fs::remove_dir_all(&path).unwrap();
        } else {
            std::fs::remove_file(&path).unwrap();
        }
        std::os::unix::fs::symlink("missing-config", &path).unwrap();
        let output = run(
            root.path(),
            home.path(),
            &["reserve", "--", "sh", "-c", "touch started"],
        );
        assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
        assert!(!root.path().join("started").exists());
    }
}

#[cfg(unix)]
#[test]
fn lock_status_refuses_dangling_record_links_instead_of_reporting_an_empty_record() {
    for ancestor in [false, true] {
        let home = tempfile::tempdir().unwrap();
        let root = repo(r#"{"schema_version":"1.0","targets":[]}"#);
        let path = if ancestor {
            home.path().join("locks")
        } else {
            std::fs::create_dir(home.path().join("locks")).unwrap();
            home.path().join("locks/full-gate.lock")
        };
        std::os::unix::fs::symlink("missing-record", &path).unwrap();
        let output = run(root.path(), home.path(), &["test", "--lock-status"]);
        assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
        assert!(stderr(&output).contains("cannot read gate lock"));
        assert!(!String::from_utf8_lossy(&output.stdout).contains("no recorded holder"));
    }
}
