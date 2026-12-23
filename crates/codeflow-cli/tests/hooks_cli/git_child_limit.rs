//! TSK-1765: the guards end a Git child they run to read state after three
//! seconds and refuse the command. That is the right answer on a busy
//! runner, and it hides the verdict a test asks for. [`settled`] runs such a
//! case again, so a test judges the verdict and never the machine.

use std::process::Output;
use std::time::{Duration, Instant};

/// The limit the guards put on such a child
/// (`crates/codeflow-core/src/security/git_config.rs`).
const LIMIT: Duration = Duration::from_secs(3);

/// How often a case runs in all before its time-outs fail the test.
const RUNS: usize = 3;

/// Every reason a refusal gives when the limit ended a reading. The first
/// names nothing else. The second also stands for output that cannot be read
/// or is too long. The others replace the reason, so they stand for every
/// reading fault as well.
///
/// Two readings give no reason of their own when the limit ends them: the
/// repository check of an agent's push form (`agent_transport.rs`) and the
/// check for a `post-index-change` hook (`ref_authority.rs`). They only
/// withhold a relief, so a case that needs one fails at once.
const REASONS: [&str; 6] = [
    "cannot verify Git configuration: child exceeded 3 seconds",
    "cannot verify Git configuration: read failed or exceeded 3 seconds / 4 MiB",
    "cannot read the Git configuration that defines an alias",
    "cannot list the files the Git call stages",
    "cannot establish that a Git directory or work tree the line sets is the repository Git would use without it",
    "its configuration cannot be read",
];

/// Whether `out`, the answer of a hook that ran for `took`, is the refusal
/// the limit causes. A child that reached the limit kept the hook running
/// for at least that long. A real reading fault has no such wait, so the
/// time tells the two apart where the reason does not.
fn timed_out(out: &Output, took: Duration) -> bool {
    let stderr = String::from_utf8_lossy(&out.stderr);
    out.status.code() == Some(2)
        && took >= LIMIT
        && REASONS.iter().any(|reason| stderr.contains(reason))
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

    const SLOW: Duration = Duration::from_millis(3_100);
    const FAST: Duration = Duration::from_millis(200);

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
        for reason in REASONS {
            let (out, runs) = settle(&[(2, reason, SLOW), (0, "", FAST)]);
            assert_eq!((out.status.code(), runs), (Some(0), 2), "{reason}");
            // A wrong answer after a time-out is the answer, too.
            let (out, runs) = settle(&[(2, reason, SLOW), (2, "another rule", FAST)]);
            assert_eq!(out.stderr, b"another rule", "{reason}");
            assert_eq!(runs, 2, "{reason}");
        }
        let (out, runs) = settle(&[(2, REASONS[0], SLOW), (2, REASONS[2], SLOW), (0, "", FAST)]);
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
            (1, REASONS[0], SLOW),
            // A real reading fault gives the same reason without the wait.
            (2, REASONS[1], FAST),
            (2, REASONS[2], FAST),
            (2, REASONS[3], FAST),
            (2, REASONS[4], FAST),
            (2, REASONS[5], FAST),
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
            (2, REASONS[0], SLOW),
            (2, REASONS[1], SLOW),
            (2, REASONS[2], SLOW),
        ]);
    }

    /// The guards still write every reason and still have this limit, so a
    /// changed text or limit is changed here too.
    #[test]
    fn the_reasons_and_the_limit_are_the_guards_own() {
        let reader = include_str!("../../../codeflow-core/src/security/git_config.rs");
        for (reason, source) in REASONS.into_iter().zip([
            reader,
            reader,
            include_str!("../../../codeflow-core/src/security/interpreter/git_reads.rs"),
            include_str!("../../../codeflow-core/src/security/interpreter/git_staging.rs"),
            include_str!("../../../codeflow-core/src/security/interpreter/git_repository.rs"),
            include_str!("../../../codeflow-core/src/hooks/git_guard.rs"),
        ]) {
            assert!(source.contains(reason), "no longer written: {reason}");
        }
        let limit = format!("Instant::now() + Duration::from_secs({})", LIMIT.as_secs());
        assert!(reader.contains(&limit));
    }

    /// The real guard with a Git child that is slow once: the guard refuses
    /// with the reason that does not name the limit, and the runner every
    /// case uses comes to the verdict in the next run.
    #[cfg(unix)]
    #[test]
    fn a_child_that_is_slow_once_leaves_the_verdict() {
        use super::super::{
            codeflow, git, guard_payload, init_repo, run_once, run_with_stdin, write_agent_policy,
        };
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
        // The read that sleeps, counted down by each one.
        let count = dir.path().join("count");
        let wrapper = bin.join("git");
        std::fs::write(
            &wrapper,
            format!(
                "#!/bin/sh\ncase \" $* \" in *' --show-prefix '*) n=$(($(cat '{0}') - 1)); echo $n > '{0}'; if [ $n -eq 0 ]; then sleep 4; fi ;; esac\nexec '{real}' \"$@\"\n",
                count.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = std::env::join_paths(
            std::iter::once(bin).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
        )
        .unwrap();
        let mut cmd = codeflow();
        cmd.args(["hook", "git-guard"])
            .current_dir(&root)
            .env("PATH", &path);
        let payload = guard_payload("git inspect", &root);
        // The guard reads the configuration several times. One of these
        // reads is the alias reading that drops the reason of its failure.
        let nth = (1..=12)
            .find(|nth| {
                std::fs::write(&count, nth.to_string()).unwrap();
                let start = Instant::now();
                let out = run_once(&mut cmd, payload.as_bytes());
                String::from_utf8_lossy(&out.stderr).contains(REASONS[2])
                    && timed_out(&out, start.elapsed())
            })
            .expect("a slow alias reading gives its own reason");
        std::fs::write(&count, nth.to_string()).unwrap();
        let out = run_with_stdin(&mut cmd, &payload);
        let left = std::fs::read_to_string(&count).unwrap();
        assert!(left.trim().parse::<i32>().unwrap() < 0, "ran once: {left}");
        assert_eq!(out.status.code(), Some(0), "{out:?}");
    }
}
