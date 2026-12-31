//! TSK-1830 AC-5: the journey of a session that ends programs, through the
//! real exec-guard hook protocol in a scratch project made by
//! `codeflow init --minimal`, whose shipped policy does not list
//! `security.process_kill`: such a kill warns, and with the key at `block`
//! it is refused.
//!
//! A command the hook allows is then run the way a harness runs it, with
//! `sh -c`; a refused one is never run. The only process this test ends is
//! the one it started itself, by its number.

use super::{codeflow, guard_payload, init_repo, run_with_stdin};
use std::path::Path;
use std::process::{Command, Output};

/// The verdict of one hook on `command` in `dir`.
fn hook(name: &str, command: &str, dir: &Path) -> Output {
    run_with_stdin(
        codeflow()
            .args(["hook", name, "--contract", "3"])
            .current_dir(dir),
        &guard_payload(command, dir),
    )
}

/// Both session guards allow `command`, as the harness runs them before a
/// shell call; the journey line is printed for the evidence.
fn allowed(command: &str, dir: &Path) -> bool {
    ["git-guard", "exec-guard"].iter().all(|name| {
        let out = hook(name, command, dir);
        println!(
            "journey: {name} on `{command}`: exit {:?}",
            out.status.code()
        );
        out.status.code() == Some(0)
    })
}

#[test]
fn a_session_ends_only_its_own_program_by_number_and_reads_a_sed_range() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    init_repo(root, "feat/journey");
    let installed = codeflow()
        .args(["init", "--minimal", "--yes"])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(installed.status.success(), "{installed:?}");
    let policy = std::fs::read_to_string(root.join(".codeflow/policy.json")).unwrap();
    assert!(!policy.contains("process_kill"), "{policy}");

    // 4.3.1 let a kill by pattern pass, so the policy as shipped warns.
    let warned = hook("exec-guard", "pkill -f cargo", root);
    let stderr = String::from_utf8_lossy(&warned.stderr);
    assert_eq!(warned.status.code(), Some(0), "{stderr}");
    assert!(stderr.contains("security.process_kill (warn)"), "{stderr}");

    // Set to block, it is refused with the one message of AC-3.
    let mut set: serde_json::Value = serde_json::from_str(&policy).unwrap();
    set["security"]["process_kill"] = "block".into();
    super::write_agent_policy(root, &set.to_string());
    let refused = hook("exec-guard", "pkill -f cargo", root);
    let stderr = String::from_utf8_lossy(&refused.stderr);
    println!("journey: exec-guard on `pkill -f cargo`:\n{stderr}");
    assert_eq!(refused.status.code(), Some(2), "{stderr}");
    assert_eq!(
        stderr
            .matches("BLOCKED — policy rule security.process_kill (block)")
            .count(),
        1,
        "{stderr}"
    );
    assert!(
        stderr.contains("`pkill` can end the programs of every other session"),
        "{stderr}"
    );
    assert!(
        stderr.contains("end only a process that you started, by its number"),
        "{stderr}"
    );

    // The test's own program, ended by its number once the guards allow it.
    let mut own = Command::new("sleep").arg("300").spawn().unwrap();
    let line = format!("kill {}", own.id());
    assert!(allowed(&line, root), "{line}");
    let ran = Command::new("sh")
        .args(["-c", &line])
        .current_dir(root)
        .status()
        .unwrap();
    assert!(ran.success(), "{line}");
    let ended = own.wait().unwrap();
    println!("journey: `{line}` ran; the program ended: {ended}");
    assert!(!ended.success(), "{ended}");

    // The sed range of AC-4 on an ordinary record, with a second command.
    let tasks = root.join("project-management/tasks");
    std::fs::create_dir_all(&tasks).unwrap();
    std::fs::write(
        tasks.join("TSK-1741.md"),
        "# TSK-1741\n\n## Description\n\nx\n\n## Acceptance Criteria\n\n- AC-1 x\n",
    )
    .unwrap();
    for line in [
        "sed -n '/## Acceptance/,$p' project-management/tasks/TSK-1741.md",
        "sed -n '/## Acceptance/,$p' project-management/tasks/TSK-1741.md | head -3",
    ] {
        assert!(allowed(line, root), "{line}");
        let out = Command::new("sh")
            .args(["-c", line])
            .current_dir(root)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        println!("journey: `{line}` printed:\n{text}");
        assert!(out.status.success(), "{line}");
        assert!(text.starts_with("## Acceptance Criteria\n"), "{text}");
        assert!(!text.contains("## Description"), "{text}");
    }
}
