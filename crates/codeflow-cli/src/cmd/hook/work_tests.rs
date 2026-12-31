//! The work of a whole guard on long chains of commands, counted and not
//! timed (TSK-1774). It is the memory the guard's process asks for from the
//! payload to the refusal: reading the policy and the repository, asking Git,
//! judging the line and writing the reason. Work that is done again for every
//! command of a line builds its text and its lists again, so it asks for that
//! memory again.
//!
//! `a_long_chain_costs_no_quadratic_work` in `git_guard.rs` counts the text
//! the evaluation splits. It sees a scan that asks for no memory; this count
//! sees every other part of the guard.

use std::alloc::{GlobalAlloc, Layout, System};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

/// The system's allocator, which adds up the bytes this process asks for.
struct Counting;

static ASKED: AtomicU64 = AtomicU64::new(0);

fn asked(bytes: usize) {
    ASKED.fetch_add(bytes as u64, Ordering::Relaxed);
}

// SAFETY: every call goes to `System` with the arguments it was given, and
// the count beside it asks for no memory itself.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        asked(layout.size());
        System.alloc(layout)
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        asked(layout.size());
        System.alloc_zeroed(layout)
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        asked(new_size);
        System.realloc(ptr, layout, new_size)
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        System.dealloc(ptr, layout);
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

/// Names the guard a run of this test binary measures, in place of testing.
const GUARD: &str = "CODEFLOW_TEST_GUARD_WORK";

/// Precedes the result of such a run in its output.
const RESULT: &str = "guard work: ";

/// The guards that judge a chain.
const BOTH: &[&str] = &["git-guard", "exec-guard"];
const EXEC: &[&str] = &["exec-guard"];

/// Runs one guard on the payload at stdin, without the deadline of a real
/// hook, and prints its exit code and the bytes it asked for.
fn measure(guard: &str) {
    let mut payload = String::new();
    std::io::stdin().read_to_string(&mut payload).unwrap();
    let before = ASKED.load(Ordering::Relaxed);
    let code = match guard {
        "git-guard" => super::git_guard(&payload),
        "exec-guard" => super::exec_guard(&payload),
        other => panic!("no work is counted for {other}"),
    };
    let bytes = ASKED.load(Ordering::Relaxed) - before;
    println!("{RESULT}{code} {bytes}");
}

/// The bytes `guard` asks for to refuse `line`. Each count has a process of
/// its own, so no other test adds to it, and it reads nothing of the host.
fn work(root: &Path, guard: &str, line: &str) -> u64 {
    let home = root.parent().unwrap();
    let payload = home.join("payload.json");
    let call = serde_json::json!({
        "tool_name": "Bash", "tool_input": {"command": line}, "cwd": root
    });
    std::fs::write(&payload, call.to_string()).unwrap();
    let mut run = Command::new(std::env::current_exe().unwrap());
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            run.env_remove(name);
        }
    }
    let out = run
        .args([
            "--exact",
            "cmd::hook::work_tests::a_long_chain_costs_the_whole_guard_no_quadratic_work",
            "--nocapture",
        ])
        .env(GUARD, guard)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("CODEFLOW_HOME", home.join("codeflow"))
        .env("SHELL", "/bin/bash")
        .env_remove("CDPATH")
        .current_dir(root)
        .stdin(Stdio::from(std::fs::File::open(&payload).unwrap()))
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let result = stdout.lines().find_map(|line| line.split_once(RESULT));
    let Some((_, result)) = result else {
        panic!("{guard} gave no count: {stdout}\n{stderr}");
    };
    let (code, bytes) = result.trim().split_once(' ').unwrap();
    // The guard names the last command, or the limit on the scripts it reads
    // within one line. A refusal for any other reason, such as a Git that did
    // not answer in time, is not the work of judging the line.
    assert_eq!(code, "2", "{guard} let the chain pass: {stderr}");
    let judged = ["$PWD/x", "shell code exceeds the bounded reading"];
    assert!(
        judged.iter().any(|reason| stderr.contains(reason)),
        "{guard}: {stderr}"
    );
    bytes.parse().unwrap()
}

fn guard_work_repo() -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap().join("repo");
    std::fs::create_dir(&root).unwrap();
    git2::Repository::init(&root).unwrap();
    std::fs::create_dir(root.join(".codeflow")).unwrap();
    std::fs::write(
        root.join(".codeflow/policy.json"),
        r#"{"git":{"protected_branches":["main"],"root_checkout_commits":"off"}}"#,
    )
    .unwrap();
    (temp, root)
}

/// The chains that `shell_expansion_chains_have_bounded_guard_time` runs
/// through the command line. From one length to its double, and from there to the double
/// of that, a guard whose work follows the length does twice as much more; one
/// that comes back to the whole line for each command does four times as much
/// more. The same for every length, the start and the policy cancel out.
///
/// Up to 64 directories a line joined by `&&` costs more than its length,
/// because the guard lists each place the line may be in, so the first forms
/// start past that limit.
///
/// On Windows each `cd d###` joined by `&&` makes the place one name deeper,
/// and Windows reads such long paths to the end, so that chain's work follows
/// the sum of the path lengths, which grows with the square of the length.
/// There the `&&` chain is also measured with places of one depth (absolute
/// paths) under the same limit, and the deepening chain against the growth of
/// its path lengths, which a guard repeating every earlier command's work for
/// each command still exceeds. Open point: the guard reads the whole path
/// again at each step instead of following the place from the step before.
#[test]
fn a_long_chain_costs_the_whole_guard_no_quadratic_work() {
    if let Ok(guard) = std::env::var(GUARD) {
        return measure(&guard);
    }
    let (_temp, root) = guard_work_repo();
    // As the guard spells the root: without a verbatim prefix, and with `/`
    // so the single-quoted word reads the same on every shell grammar.
    let spelled = codeflow_core::portable_path::without_verbatim(root.clone());
    let root_len = spelled.as_os_str().len();
    let quoted_root = inside_single_quotes(&spelled.to_string_lossy().replace('\\', "/"));
    let failures = judge_chains(&root, &quoted_root, chains(root_len));
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// One chain: the guards it runs through, the command, what joins it, the
/// command after the chain, the shortest count and the measure of its growth.
type Chain = (
    &'static [&'static str],
    &'static str,
    &'static str,
    &'static str,
    usize,
    Measure,
);

/// The chains measured from a root spelled in `root_len` bytes, with the
/// Windows row of places of one depth.
fn chains(root_len: usize) -> Vec<Chain> {
    // The root goes in after each place's number, so a `#` in it stays.
    let one_depth = "cd '@ROOT@/d#'";
    let deepening = if cfg!(windows) {
        Measure::PathSum(root_len)
    } else {
        Measure::Line
    };
    let mut cases = vec![
        (BOTH, "cd d#", " || ", "rm -rf $PWD/x", 80, Measure::Line),
        (BOTH, "cd d#", " && ", "rm -rf $PWD/x", 80, deepening),
        (
            BOTH,
            "eval \"cd d#\"",
            "; ",
            "rm -rf $PWD/x",
            20,
            Measure::Line,
        ),
        (
            BOTH,
            "eval \"cd d# || cd e#\"",
            "; ",
            "rm -rf $PWD/x",
            20,
            Measure::Line,
        ),
        (
            BOTH,
            "bash <<< \"cd d#\"",
            "; ",
            "rm -rf $PWD/x",
            20,
            Measure::Line,
        ),
        (
            BOTH,
            "bash <(echo \"cd d#\")",
            "; ",
            "rm -rf $PWD/x",
            20,
            Measure::Line,
        ),
        (
            BOTH,
            "echo \"cd d#\" | bash",
            "; ",
            "rm -rf $PWD/x",
            20,
            Measure::Line,
        ),
        (
            BOTH,
            "source <(echo \"cd d#\")",
            "; ",
            "rm -rf $PWD/x",
            20,
            Measure::Line,
        ),
        (
            EXEC,
            "cd d#",
            " || ",
            "python3 tool.py $PWD/x",
            80,
            Measure::Line,
        ),
    ];
    if cfg!(windows) {
        cases.push((BOTH, one_depth, " && ", "rm -rf $PWD/x", 80, Measure::Line));
    }
    cases
}

/// Counts the work of each chain at its count, twice and four times it, and
/// returns the cases whose growth breaks their measure.
fn judge_chains(root: &Path, quoted_root: &str, cases: Vec<Chain>) -> Vec<String> {
    let mut failures = Vec::new();
    for (guards, part, join, tail, count, measure) in cases {
        for guard in guards {
            let [short, middle, long] = [count, 2 * count, 4 * count].map(|count| {
                let chain: Vec<_> = (0..count)
                    .map(|at| {
                        part.replace('#', &format!("{at:03}"))
                            .replace("@ROOT@", quoted_root)
                    })
                    .collect();
                work(root, guard, &format!("{}; {tail}", chain.join(join)))
            });
            let case = format!(
                "{guard}, `{part}` joined by `{join}`, `{tail}`: {short}, {middle}, {long} bytes"
            );
            println!("{case}");
            if !measure.holds(count, [short, middle, long]) {
                failures.push(case);
            }
        }
    }
    failures
}

/// What a chain's growth in work is measured against.
#[derive(Clone, Copy)]
enum Measure {
    /// The line's length: from one length to its double and from there to
    /// the double of that, the work may grow at most three times as much
    /// more (twice for work that follows the length, four times for a guard
    /// that comes back to the whole line for each command).
    Line,
    /// The sum of the path lengths of the places of a `cd d###` chain joined
    /// by `&&` from a root of this many bytes: the work may grow at most one
    /// and a half times as much more as that sum, the same margin as `Line`.
    PathSum(usize),
}

impl Measure {
    /// Whether the work counted at `count`, twice and four times `count`
    /// commands holds to this measure.
    fn holds(self, count: usize, [short, middle, long]: [u64; 3]) -> bool {
        let (first, second) = (middle.saturating_sub(short), long.saturating_sub(middle));
        if first == 0 {
            return false;
        }
        match self {
            Self::Line => second <= 3 * first,
            Self::PathSum(root) => {
                let [s1, s2, s4] = [count, 2 * count, 4 * count].map(|n| path_sum(root, n));
                #[allow(clippy::cast_precision_loss)]
                let (grown, paths, first) = (
                    second as f64,
                    (s4 - s2) as f64 / (s2 - s1) as f64,
                    first as f64,
                );
                grown <= 1.5 * paths * first
            }
        }
    }
}

/// The bytes of the paths of the `count` places a `cd d###` chain joined by
/// `&&` goes through from a root of `root` bytes: each adds a separator and a
/// four-byte name to the one before.
fn path_sum(root: usize, count: usize) -> u64 {
    (1..=count).map(|k| (root + 5 * k) as u64).sum()
}

/// The measure against the path lengths passes the counts hosted Windows gave
/// for the deepening `&&` chain on 2026-12-27, which grew 3.02 times as much
/// more under the line's limit of 3. A guard that repeats every earlier
/// command's path work for each command fails it, and a plain square in the
/// line, which passes it, fails the line's limit that the chain of places of
/// one depth keeps.
#[test]
fn the_path_measure_passes_deep_paths_and_fails_repeated_work() {
    let windows = [97_581_737, 176_496_845, 414_645_149];
    let root = 52; // C:\Users\RUNNER~1\AppData\Local\Temp\.tmpXXXXXX\repo
    assert!(!Measure::Line.holds(80, windows));
    assert!(Measure::PathSum(root).holds(80, windows));
    // Each command walks every earlier place again, at 40 bytes per path
    // byte: the sum over the steps of the path sums is added.
    let repeated = |n: usize| -> u64 { 40 * (1..=n).map(|k| path_sum(root, k)).sum::<u64>() };
    let walked = [0, 1, 2].map(|at| windows[at] + repeated(80 << at));
    assert!(!Measure::PathSum(root).holds(80, walked), "{walked:?}");
    // A square in the line alone grows at most four times as much more.
    let square = [0, 1, 2].map(|at| windows[at] + 100_000 * (80_u64 << at).pow(2));
    assert!(Measure::PathSum(root).holds(80, square));
    let one_depth = [0, 1, 2].map(|at| 50_000_000 * (1 << at) + 100_000 * (80_u64 << at).pow(2));
    assert!(!Measure::Line.holds(80, one_depth), "{one_depth:?}");
}

/// `text` as it is written between single quotes in a shell word: each
/// apostrophe closes the quotes, is given escaped, and opens them again.
fn inside_single_quotes(text: &str) -> String {
    text.replace('\'', "'\\''")
}

#[test]
fn a_root_with_an_apostrophe_stays_one_quoted_word() {
    assert_eq!(inside_single_quotes("C:/Temp/repo"), "C:/Temp/repo");
    assert_eq!(
        format!("cd '{}/d000'", inside_single_quotes("/tmp/it's #1/repo")),
        "cd '/tmp/it'\\''s #1/repo/d000'"
    );
}
