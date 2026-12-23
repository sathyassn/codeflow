//! TSK-1765: the guards end a Git child they run to read state after a time
//! limit and refuse the command. That is the right answer on a busy runner,
//! and it hides the verdict a test asks for. [`settled`] runs such a case
//! again, so a test judges the verdict and never the machine.
//!
//! The repetition stays after the limit rose from 3 to 8 seconds (TSK-1774):
//! the two readings that failed on a hosted runner were cut off at 3
//! seconds, so nobody knows that 8 would have been enough for them.

use codeflow_core::hooks::guard_deadline::{GUARD_DEADLINE_SECS, GUARD_GIT_READ_SECS};
use std::process::Output;
use std::time::{Duration, Instant};

/// The limit the guards put on such a child.
const LIMIT: Duration = Duration::from_secs(GUARD_GIT_READ_SECS);

/// How often a case runs in all before its time-outs fail the test.
const RUNS: usize = 3;

/// The refusal that names nothing but the limit.
pub(super) fn child_exceeded() -> String {
    format!("cannot verify Git configuration: child exceeded {GUARD_GIT_READ_SECS} seconds")
}

/// The refusal of a guard whose readings together reached its own deadline.
fn guard_deadline() -> String {
    format!("the guard reached no decision within {GUARD_DEADLINE_SECS} seconds")
}

/// The reasons that replace [`child_exceeded`], so they stand for every
/// other reading fault as well.
///
/// Two readings give no reason of their own when the limit ends them: the
/// repository check of an agent's push form (`agent_transport.rs`) and the
/// check for a `post-index-change` hook (`ref_authority.rs`). They only
/// withhold a relief, so a case that needs one fails at once.
const REPLACED: [&str; 4] = [
    "cannot read the Git configuration that defines an alias",
    "cannot list the files the Git call stages",
    "cannot establish that a Git directory or work tree the line sets is the repository Git would use without it",
    "its configuration cannot be read",
];

/// Whether the reason of a refusal can stand for a limit that was reached: a
/// Git child's, or the guard's own.
pub(super) fn names_a_limit(stderr: &str) -> bool {
    stderr.contains(&child_exceeded())
        || stderr.contains(&guard_deadline())
        || REPLACED.iter().any(|reason| stderr.contains(reason))
}

/// Whether `out`, the answer of a hook that ran for `took`, is a refusal
/// the limit causes. A child that reached the limit kept the hook running
/// for at least that long. A real reading fault has no such wait, so the
/// time tells the two apart where the reason does not.
fn timed_out(out: &Output, took: Duration) -> bool {
    out.status.code() == Some(2)
        && took >= LIMIT
        && names_a_limit(&String::from_utf8_lossy(&out.stderr))
}

/// The answer of `run` to `case`, for the caller to hold against its full
/// expected verdict. Only the limit's own refusal runs the case again, and
/// each one is printed with its text. Any other answer is returned at once,
/// right or wrong. A case that only times out fails.
pub(super) fn settled(case: &str, mut run: impl FnMut() -> Output) -> Output {
    settled_by(case, || {
        let start = Instant::now();
        let out = run();
        (out, start.elapsed())
    })
}

/// [`settled`], with the time each run took given by `run`.
fn settled_by(case: &str, mut run: impl FnMut() -> (Output, Duration)) -> Output {
    let mut last = String::new();
    for attempt in 1..=RUNS {
        let (out, took) = run();
        if !timed_out(&out, took) {
            return out;
        }
        last = String::from_utf8_lossy(&out.stderr).into_owned();
        eprintln!(
            "run {attempt} of {RUNS}: a Git child of the guard reached its limit of {} s, the hook ran {:.2} s: {case}: {last}",
            LIMIT.as_secs(),
            took.as_secs_f64()
        );
    }
    panic!("a Git child of the guard reached its limit in all {RUNS} runs of {case}: {last}");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::ExitStatus;

    #[cfg(unix)]
    fn status(code: i32) -> ExitStatus {
        std::os::unix::process::ExitStatusExt::from_raw(code << 8)
    }

    #[cfg(windows)]
    fn status(code: i32) -> ExitStatus {
        std::os::windows::process::ExitStatusExt::from_raw(code.unsigned_abs())
    }

    fn answer(code: i32, stderr: &str) -> Output {
        Output {
            status: status(code),
            stdout: Vec::new(),
            stderr: stderr.as_bytes().to_vec(),
        }
    }

    const SLOW: Duration = Duration::from_millis(GUARD_GIT_READ_SECS * 1_000 + 100);
    const FAST: Duration = Duration::from_millis(200);

    /// Every reason a refusal gives when the limit ended a reading.
    fn reasons() -> Vec<String> {
        [child_exceeded(), guard_deadline()]
            .into_iter()
            .chain(REPLACED.map(String::from))
            .collect()
    }

    /// Gives `answers` in order and returns the settled one with the number
    /// of runs it took.
    fn settle(answers: &[(i32, &str, Duration)]) -> (Output, usize) {
        let mut runs = 0;
        let out = settled_by("a case", || {
            let (code, stderr, took) = answers[runs];
            runs += 1;
            (answer(code, stderr), took)
        });
        (out, runs)
    }

    #[test]
    fn a_time_out_runs_the_case_again_and_the_next_answer_counts() {
        for reason in &reasons() {
            let (out, runs) = settle(&[(2, reason, SLOW), (0, "", FAST)]);
            assert_eq!((out.status.code(), runs), (Some(0), 2), "{reason}");
            // A wrong answer after a time-out is the answer, too.
            let (out, runs) = settle(&[(2, reason, SLOW), (2, "another rule", FAST)]);
            assert_eq!(out.stderr, b"another rule", "{reason}");
            assert_eq!(runs, 2, "{reason}");
        }
        let (out, runs) = settle(&[
            (2, &child_exceeded(), SLOW),
            (2, REPLACED[0], SLOW),
            (0, "", FAST),
        ]);
        assert_eq!((out.status.code(), runs), (Some(0), 3));
    }

    #[test]
    fn every_other_answer_counts_at_once() {
        for (code, stderr, took) in [
            // Right at once, on a slow machine as well.
            (0, "", FAST),
            (0, "", SLOW),
            (2, "policy rule git.push_to_protected (block)", FAST),
            // Wrong at once: another reason, however long it took, and
            // another exit code.
            (2, "policy rule git.hook_integrity (block)", SLOW),
            (
                2,
                "cannot verify Git configuration: output is over 4 MiB",
                SLOW,
            ),
            (1, &child_exceeded(), SLOW),
            // A real reading fault gives the same reason without the wait.
            (2, REPLACED[0], FAST),
            (2, REPLACED[1], FAST),
            (2, REPLACED[2], FAST),
            (2, REPLACED[3], FAST),
        ] {
            let (out, runs) = settle(&[(code, stderr, took)]);
            assert_eq!(out.status.code(), Some(code), "{stderr}");
            assert_eq!(out.stderr, stderr.as_bytes());
            assert_eq!(runs, 1, "{stderr}");
        }
    }

    #[test]
    #[should_panic(expected = "reached its limit in all 3 runs of a case")]
    fn three_time_outs_fail() {
        settle(&[
            (2, &child_exceeded(), SLOW),
            (2, &guard_deadline(), SLOW),
            (2, REPLACED[0], SLOW),
        ]);
    }

    /// The guards still write every reason that replaces the limit's own, so
    /// a changed text is changed here too. The tests below and
    /// `a_guard_stalled_on_a_fifo_include_refuses_at_its_deadline` see the
    /// two texts that name a limit.
    #[test]
    fn the_replaced_reasons_are_the_guards_own() {
        for (reason, source) in REPLACED.into_iter().zip([
            include_str!("../../../codeflow-core/src/security/interpreter/git_reads.rs"),
            include_str!("../../../codeflow-core/src/security/interpreter/git_staging.rs"),
            include_str!("../../../codeflow-core/src/security/interpreter/git_repository.rs"),
            include_str!("../../../codeflow-core/src/hooks/git_guard.rs"),
        ]) {
            assert!(source.contains(reason), "no longer written: {reason}");
        }
    }

    /// A repository with a harmless alias, and a folder whose `git` runs
    /// `script` first and then the real Git, for the front of `PATH`.
    #[cfg(unix)]
    fn repository_with_a_git_that(
        script: &str,
    ) -> (tempfile::TempDir, std::path::PathBuf, std::ffi::OsString) {
        use super::super::{git, init_repo, write_agent_policy};
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        std::fs::create_dir(&root).unwrap();
        init_repo(&root, "task/x");
        write_agent_policy(
            &root,
            r#"{"git":{"root_checkout_commits":"off","hook_integrity":"block"},"security":{"secret_reads":"block","outward_actions":"off"}}"#,
        );
        git(&root, &["config", "alias.inspect", "status"]);
        let real = std::process::Command::new("sh")
            .args(["-c", "command -v git"])
            .output()
            .unwrap();
        let real = String::from_utf8(real.stdout).unwrap().trim().to_string();
        assert!(!real.is_empty(), "git is on PATH");
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let wrapper = bin.join("git");
        let script = script.replace("{dir}", dir.path().to_str().unwrap());
        std::fs::write(
            &wrapper,
            format!("#!/bin/sh\n{script}\nexec '{real}' \"$@\"\n"),
        )
        .unwrap();
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = std::env::join_paths(
            std::iter::once(bin).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
        )
        .unwrap();
        (dir, root, path)
    }

    /// The real guard with a Git child that is slow once: the guard refuses
    /// with the reason that does not name the limit, and the runner every
    /// case uses comes to the verdict in the next run.
    #[cfg(unix)]
    #[test]
    fn a_child_that_is_slow_once_leaves_the_verdict() {
        use super::super::{codeflow, guard_payload, run_once, run_with_stdin};

        // The read that sleeps, counted down by each one.
        let (dir, root, path) = repository_with_a_git_that(&format!(
            "case \" $* \" in *' --show-prefix '*) n=$(($(cat '{{dir}}/count') - 1)); echo $n > '{{dir}}/count'; if [ $n -eq 0 ]; then exec sleep {}; fi ;; esac",
            GUARD_GIT_READ_SECS + 5
        ));
        let count = dir.path().join("count");
        let mut cmd = codeflow();
        cmd.args(["hook", "git-guard"])
            .current_dir(&root)
            .env("PATH", &path);
        let payload = guard_payload("git inspect", &root);
        // Without a slow read: how many readings the guard makes in a row.
        std::fs::write(&count, "1000").unwrap();
        let start = Instant::now();
        let out = run_with_stdin(&mut cmd, &payload);
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        let left = std::fs::read_to_string(&count).unwrap();
        let readings = 1_000 - left.trim().parse::<i32>().unwrap();
        println!(
            "`git inspect`: {readings} readings in {:?}",
            start.elapsed()
        );
        // One of these reads is the alias reading that drops the reason of
        // its failure.
        let nth = (1..=readings)
            .find(|nth| {
                std::fs::write(&count, nth.to_string()).unwrap();
                let start = Instant::now();
                let out = run_once(&mut cmd, payload.as_bytes());
                println!("reading {nth} is slow: {:?} {out:?}", start.elapsed());
                String::from_utf8_lossy(&out.stderr).contains(REPLACED[0])
                    && timed_out(&out, start.elapsed())
            })
            .expect("a slow alias reading gives its own reason");
        std::fs::write(&count, nth.to_string()).unwrap();
        let out = run_with_stdin(&mut cmd, &payload);
        let left = std::fs::read_to_string(&count).unwrap();
        assert!(left.trim().parse::<i32>().unwrap() < 0, "ran once: {left}");
        assert_eq!(out.status.code(), Some(0), "{out:?}");
    }

    /// What a Git does that never answers while its guard lives. It writes
    /// its process id to `$CHILDREN`, and it ends by itself once the guard is
    /// gone, so no test leaves it behind. Then it writes to `$CHILDREN.left`:
    /// the guard went without ending it.
    #[cfg(unix)]
    const SILENT: &str = "echo $$ >> \"$CHILDREN\"; while kill -0 $PPID 2>/dev/null; do sleep 1 >/dev/null; done; echo $$ >> \"$CHILDREN.left\"; exit 1";

    /// Waits until the process `pid` is gone.
    #[cfg(unix)]
    fn wait_until_gone(pid: &str) {
        let pid: libc::pid_t = pid.parse().unwrap();
        let start = Instant::now();
        // SAFETY: signal 0 only asks whether the process exists.
        while unsafe { libc::kill(pid, 0) } == 0 {
            assert!(
                start.elapsed() < Duration::from_secs(60),
                "the Git child {pid} runs on without its guard"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// TSK-1774: a Git that never answers any reading is refused by the
    /// guard itself, however many readings a command takes. The guard has to
    /// exit by itself: a guard its harness ends at the hook timeout lets the
    /// command pass in Codex and Grok. That it exits early enough follows
    /// from the values: the assertions in `limits.rs` keep the guard's
    /// deadline inside the hook timeout. The two minutes here only end a
    /// hang.
    ///
    /// No Git child outlives its guard, the one that runs when the guard's
    /// own deadline ends it included.
    #[cfg(unix)]
    #[test]
    fn a_git_that_never_answers_is_refused_by_the_guard_itself() {
        use super::super::{codeflow, guard_payload, run_once};

        let (dir, root, path) = repository_with_a_git_that(SILENT);
        let mut deadlines = 0;
        let cases = [
            ("git-guard", "git inspect"),
            ("git-guard", "git add -A"),
            ("git-guard", "git status && git inspect && git inspect"),
            ("exec-guard", "git inspect"),
            ("exec-guard", "git add -A"),
        ];
        let (answers, answered) = std::sync::mpsc::channel();
        for (at, (guard, command)) in cases.into_iter().enumerate() {
            let children = dir.path().join(format!("children-{at}"));
            let mut cmd = codeflow();
            cmd.args(["hook", guard, "--contract", "3"])
                .current_dir(&root)
                .env("PATH", &path)
                .env("CHILDREN", &children);
            let payload = guard_payload(command, &root);
            let answers = answers.clone();
            std::thread::spawn(move || {
                let start = Instant::now();
                let out = run_once(&mut cmd, payload.as_bytes());
                let _ = answers.send((guard, command, out, start.elapsed(), children));
            });
        }
        for _ in cases {
            let (guard, command, out, took, children) = answered
                .recv_timeout(Duration::from_secs(120))
                .expect("every guard exits by itself");
            let pids = std::fs::read_to_string(&children).unwrap_or_default();
            let stderr = String::from_utf8_lossy(&out.stderr);
            println!(
                "{guard} `{command}`: {} Git children, {took:?}: {stderr}",
                pids.lines().count()
            );
            assert!(!pids.is_empty(), "{guard} `{command}` asked no Git");
            assert_eq!(out.status.code(), Some(2), "{guard} `{command}`: {stderr}");
            assert!(timed_out(&out, took), "{guard} `{command}`: {stderr}");
            deadlines += usize::from(stderr.contains(&guard_deadline()));
            pids.lines().for_each(wait_until_gone);
            let left = std::fs::read_to_string(children.with_extension("left"));
            assert!(
                left.is_err(),
                "{guard} `{command}` left its child: {left:?}"
            );
        }
        assert!(deadlines > 0, "no guard ended at its own deadline");
    }
}
