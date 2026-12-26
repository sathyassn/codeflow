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
use std::path::Path;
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

/// The chains that `shell_expansion_chains_have_bounded_guard_time` runs
/// through the command line. From one length to its double, and from there to the double
/// of that, a guard whose work follows the length does twice as much more; one
/// that comes back to the whole line for each command does four times as much
/// more. The same for every length, the start and the policy cancel out.
///
/// Up to 64 directories a line joined by `&&` costs more than its length,
/// because the guard lists each place the line may be in, so the first forms
/// start past that limit.
#[test]
fn a_long_chain_costs_the_whole_guard_no_quadratic_work() {
    if let Ok(guard) = std::env::var(GUARD) {
        return measure(&guard);
    }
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
    let mut failures = Vec::new();
    for (guards, part, join, tail, count) in [
        (BOTH, "cd d#", " || ", "rm -rf $PWD/x", 80),
        (BOTH, "cd d#", " && ", "rm -rf $PWD/x", 80),
        (BOTH, "eval \"cd d#\"", "; ", "rm -rf $PWD/x", 20),
        (BOTH, "eval \"cd d# || cd e#\"", "; ", "rm -rf $PWD/x", 20),
        (BOTH, "bash <<< \"cd d#\"", "; ", "rm -rf $PWD/x", 20),
        (BOTH, "bash <(echo \"cd d#\")", "; ", "rm -rf $PWD/x", 20),
        (BOTH, "echo \"cd d#\" | bash", "; ", "rm -rf $PWD/x", 20),
        (BOTH, "source <(echo \"cd d#\")", "; ", "rm -rf $PWD/x", 20),
        (EXEC, "cd d#", " || ", "python3 tool.py $PWD/x", 80),
    ] {
        for guard in guards {
            let [short, middle, long] = [count, 2 * count, 4 * count].map(|count| {
                let chain: Vec<_> = (0..count)
                    .map(|at| part.replace('#', &format!("{at:03}")))
                    .collect();
                work(&root, guard, &format!("{}; {tail}", chain.join(join)))
            });
            let case = format!(
                "{guard}, `{part}` joined by `{join}`, `{tail}`: {short}, {middle}, {long} bytes"
            );
            println!("{case}");
            let (first, second) = (middle.saturating_sub(short), long.saturating_sub(middle));
            if first == 0 || second > 3 * first {
                failures.push(case);
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
