//! `codeflow reserve` uses few jobs unless it is asked for more, says the
//! number before the command starts, and hands it to the programs that the
//! command starts.

use super::{command, repo, spawn, stderr, wait_for};
use std::path::Path;
use std::process::Command;

/// Prints what the build tools read, one `name=value` line each.
const SHOW: &str = "for name in CARGO_BUILD_JOBS NEXTEST_TEST_THREADS RUST_TEST_THREADS \
                    CODEFLOW_ORACLE_WORKERS GOMAXPROCS GOFLAGS; do \
                    eval \"echo $name=\\$$name\"; done";

const COUNTS: [&str; 4] = [
    "CARGO_BUILD_JOBS",
    "NEXTEST_TEST_THREADS",
    "CODEFLOW_ORACLE_WORKERS",
    "GOMAXPROCS",
];

fn budget(host_jobs: usize, worker_budget: usize) -> String {
    format!(
        r#"{{"schema_version":"1.0","execution":{{"host_jobs":{host_jobs},"worker_budget":{worker_budget}}},"targets":[]}}"#
    )
}

/// `codeflow reserve <options> -- sh -c <script>`, without the limits of the
/// run that these tests themselves are part of.
fn reserve(dir: &Path, home: &Path, options: &[&str], script: &str) -> Command {
    let mut args = vec!["reserve"];
    args.extend(options);
    args.extend(["--", "sh", "-c", script]);
    let mut cmd = command(dir, home, &args);
    for name in COUNTS.into_iter().chain(["RUST_TEST_THREADS", "GOFLAGS"]) {
        cmd.env_remove(name);
    }
    cmd
}

/// The variables the command saw, and what `reserve` said.
fn seen(config: &str, options: &[&str], set: &[(&str, &str)]) -> (Vec<String>, String) {
    let dir = repo(config);
    let home = tempfile::tempdir().unwrap();
    let output = reserve(dir.path(), home.path(), options, SHOW)
        .envs(set.iter().copied())
        .output()
        .unwrap();
    let said = stderr(&output);
    assert!(output.status.success(), "{said}");
    let vars = String::from_utf8(output.stdout).unwrap();
    // `reserve` indents the lines it passes on.
    let vars = vars.lines().map(|line| line.trim_start().to_string());
    (vars.collect(), said)
}

fn assert_counts(vars: &[String], jobs: usize) {
    for name in COUNTS {
        assert!(vars.contains(&format!("{name}={jobs}")), "{vars:?}");
    }
    assert!(
        vars.contains(&"RUST_TEST_THREADS=1".to_string()),
        "{vars:?}"
    );
}

fn cores() -> usize {
    std::thread::available_parallelism().unwrap().get()
}

#[test]
fn the_default_is_a_quarter_of_the_processors() {
    let (vars, said) = seen(&budget(64, 64), &[], &[]);
    let jobs = (cores() / 4).max(1);
    assert_counts(&vars, jobs);
    let line = format!("default jobs={jobs} on {} processors", cores());
    assert!(said.contains(&line), "{said}");
    assert!(
        said.contains(&format!("workers: jobs={jobs}, nextest={jobs}")),
        "{said}"
    );
}

/// `host_jobs` stands for the processors a project may use, so two of them
/// are a machine with two processors.
#[test]
fn two_processors_give_one_job_and_two_when_asked() {
    let config = budget(2, 9);
    assert_counts(&seen(&config, &[], &[]).0, 1);
    assert_counts(&seen(&config, &["--jobs", "2"], &[]).0, 2);
    assert_counts(&seen(&config, &["--jobs", "3"], &[]).0, 2);
}

#[test]
fn a_number_is_used_when_asked_for_and_lowered_when_too_high() {
    let config = budget(12, 9);
    let (vars, said) = seen(&config, &["--jobs", "5"], &[]);
    assert_counts(&vars, 5);
    assert!(said.contains("asked for jobs=5"), "{said}");

    let (vars, said) = seen(&config, &["--jobs", "9"], &[]);
    assert_counts(&vars, 9);
    assert!(!said.contains("above"), "{said}");

    let (vars, said) = seen(&config, &["--jobs", "10"], &[]);
    assert_counts(&vars, 9);
    assert!(
        said.contains("--jobs 10 is above the 9 jobs a command may use here; jobs=9"),
        "{said}"
    );
}

#[test]
fn a_number_that_is_no_count_starts_nothing() {
    let dir = repo(&budget(4, 4));
    let home = tempfile::tempdir().unwrap();
    for number in ["0", "-1", "two", ""] {
        let option = format!("--jobs={number}");
        let output = reserve(dir.path(), home.path(), &[&option], "touch started")
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{number}");
        assert!(!dir.path().join("started").exists(), "{number}");
    }
}

/// A smaller number in the environment stays, a larger one gives way, and
/// each variable is judged on its own.
#[test]
fn a_smaller_number_in_the_environment_stays() {
    let set = [
        ("CARGO_BUILD_JOBS", "2"),
        ("NEXTEST_TEST_THREADS", "50"),
        ("GOMAXPROCS", "1"),
        ("GOFLAGS", "-mod=mod -p=8 -parallel=2"),
    ];
    let (vars, said) = seen(&budget(4, 4), &["--jobs", "3"], &set);
    assert_eq!(
        vars,
        [
            "CARGO_BUILD_JOBS=2",
            "NEXTEST_TEST_THREADS=3",
            "RUST_TEST_THREADS=1",
            "CODEFLOW_ORACLE_WORKERS=3",
            "GOMAXPROCS=1",
            "GOFLAGS=-mod=mod -p=3 -parallel=2",
        ]
    );
    assert!(
        said.contains("workers: jobs=2, nextest=3, rust-tests=1, oracle=3, go=1"),
        "{said}"
    );
}

/// Both run at once. The second one finds the machine taken and gets a
/// share, and each says its number while its command still runs.
#[test]
fn two_reservations_at_once_share_the_machine() {
    let dir = repo(&budget(4, 4));
    let other = repo(&budget(4, 4));
    let home = tempfile::tempdir().unwrap();
    let hold = "while ! test -f release; do sleep 0.01; done";

    let (mut first, first_said, _out) =
        spawn(reserve(dir.path(), home.path(), &["--jobs", "4"], hold));
    wait_for(&first_said, "workers: jobs=4");
    wait_for(&first_said, "started process");

    let (mut second, second_said, _out) =
        spawn(reserve(other.path(), home.path(), &["--jobs", "4"], hold));
    wait_for(
        &second_said,
        "2 heavy runs share this host's 4 jobs; this command uses 2",
    );
    wait_for(&second_said, "workers: jobs=2");
    wait_for(&second_said, "started process");

    // The small default fits beside both and is not lowered.
    let third = reserve(dir.path(), home.path(), &[], "true")
        .output()
        .unwrap();
    assert!(third.status.success(), "{}", stderr(&third));
    assert!(
        !stderr(&third).contains("share this host"),
        "{}",
        stderr(&third)
    );

    assert!(first.try_wait().unwrap().is_none(), "the first still runs");
    assert!(
        second.try_wait().unwrap().is_none(),
        "the second still runs"
    );
    for running in [&dir, &other] {
        std::fs::write(running.path().join("release"), "").unwrap();
    }
    assert!(first.wait().unwrap().success());
    assert!(second.wait().unwrap().success());
}
