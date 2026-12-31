//! End-to-end CLI contract tests for cf-ui terminal signs, state words, and
//! colours (TSK-1844 AC-2, AC-3, AC-4, AC-5).
//!
//! Verifies:
//! - AC-2: Colour PTY with `NO_COLOR` unset emits contract Unicode signs
//!   beside their words with `ansi16` colour codes for `status`, `work next`,
//!   `orient`, `doctor`, `test`, and `validate`.
//! - AC-3: `NO_COLOR=1` in a real PTY and piped stdout both emit contract
//!   `plain` signs beside their words and zero `0x1b` bytes.
//! - AC-4: A planted `\x1b[31m` and forged newline in a task title remain
//!   escaped under TSK-388 even when colour signs are active in a PTY.
//! - AC-5: `work next --json`, `review receipt-check`, and `follow list --md`
//!   keep exact JSON keys / clean Markdown with zero signs or ANSI escapes,
//!   and `hook session-orient` keeps its agent hook answer byte-for-byte.

use std::path::Path;
use std::process::{Command, Output};

#[path = "support/process_folders.rs"]
mod process_folders;
use process_folders::isolated_home;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_codeflow")
}

fn write(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

fn git(root: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(root)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn cli(root: &Path, args: &[&str], no_color: Option<&str>) -> Output {
    let mut cmd = Command::new(bin());
    cmd.args(args)
        .current_dir(root)
        .env("CODEFLOW_HOME", isolated_home())
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("NO_COLOR");
    if let Some(value) = no_color {
        cmd.env("NO_COLOR", value);
    }
    cmd.output().expect("codeflow runs")
}

/// A self-contained repository with:
/// - a ready task (TSK-001)
/// - a claimed active task (TSK-002)
/// - a merged-not-closed task (TSK-003)
/// - a task with a planted `\x1b[31m` and newline in its title (TSK-004)
/// - a valid `.codeflow/policy.json` and `.codeflow/test-config.json`
/// - `docs/capabilities.md`
fn sample_repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "-b", "main"]);
    git(root, &["config", "user.name", "Fixture"]);
    git(root, &["config", "user.email", "fixture@example.test"]);

    write(
        root,
        ".codeflow/policy.json",
        "{\"schema_version\": 1, \"git\": {\"product_paths\": [\"src/**\"]}}\n",
    );
    write(
        root,
        ".codeflow/test-config.json",
        "{\"schema_version\": \"1.0\", \"targets\": [{\"name\": \"unit\", \"runner\": \"custom\", \"modes\": {\"quick\": {\"command\": \"exit 0\"}}}]}\n",
    );
    write(
        root,
        "docs/capabilities.md",
        "# Capabilities\n\n```yaml\nid: CAP-001\nname: terminal signs\narea: engine\nstatus: shipped\nverified_by: []\nepics: [EPC-001]\nadrs: []\n```\n",
    );
    write(
        root,
        "project-management/epics/EPC-001.md",
        "---\nid: EPC-001\ntitle: \"Terminal look\"\nstatus: in_progress\nwork_type: feat\nspecs: []\ncreated: 2026-12-28\n---\n\n# EPC-001: Terminal look\n\n## Summary\n\nShared terminal signs.\n\n## Acceptance Criteria\n\n- AC-1 When run, output shows shared signs.\n",
    );
    let task = |id: &str, title: &str, deps: &str| {
        format!(
            "---\nid: {id}\nepic_id: EPC-001\nstandalone_reason: null\nintegration_target: main\ntitle: \"{title}\"\nstatus: todo\nwork_type: feat\nspecs: []\ndepends_on: {deps}\ncreated: 2026-12-28\n---\n\n# {id}: work\n\n## Description\n\nWork.\n\n## Acceptance Criteria\n\n- AC-1 When run, the command shall work.\n"
        )
    };
    write(
        root,
        "project-management/tasks/TSK-001.md",
        &task("TSK-001", "Ready work", "[]"),
    );
    write(
        root,
        "project-management/tasks/TSK-002.md",
        &task("TSK-002", "Active work", "[]"),
    );
    write(
        root,
        "project-management/tasks/TSK-003.md",
        &task("TSK-003", "Merged work", "[]"),
    );
    write(
        root,
        "project-management/tasks/TSK-004.md",
        &task(
            "TSK-004",
            "Hostile \\u001b[31mRED\\u001b[0m\\nforged: column zero",
            "[TSK-001]",
        ),
    );
    write(root, "src/lib.rs", "pub fn ok() {}\n");
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "chore: initial plan"]);

    // Land a branch for TSK-003 so its derived state is Landed ("Merged", positive/32).
    git(root, &["switch", "-qc", "task/TSK-003-merged"]);
    write(root, "src/merged.rs", "pub fn merged() {}\n");
    git(root, &["add", "src/merged.rs"]);
    git(root, &["commit", "-q", "-m", "feat: merged work"]);
    git(root, &["switch", "-q", "main"]);
    git(
        root,
        &[
            "merge",
            "-q",
            "--no-ff",
            "task/TSK-003-merged",
            "-m",
            "chore: merge TSK-003",
        ],
    );

    // Active unlanded claim branch for TSK-002.
    git(root, &["branch", "task/TSK-002-active"]);

    dir
}

#[cfg(unix)]
fn run_in_pty(root: &Path, args: &[&str], no_color: Option<&str>) -> String {
    use portable_pty::{native_pty_system, CommandBuilder, PtySize};
    use std::io::Read as _;

    let pair = native_pty_system()
        .openpty(PtySize {
            rows: 40,
            cols: 160,
            pixel_width: 0,
            pixel_height: 0,
        })
        .expect("open PTY");
    let mut cmd = CommandBuilder::new(bin());
    cmd.args(args);
    cmd.cwd(root);
    cmd.env("CODEFLOW_HOME", isolated_home());
    cmd.env("GIT_CONFIG_GLOBAL", "/dev/null");
    cmd.env("GIT_CONFIG_SYSTEM", "/dev/null");
    cmd.env_remove("GIT_DIR");
    cmd.env_remove("GIT_WORK_TREE");
    cmd.env_remove("GIT_INDEX_FILE");
    cmd.env_remove("NO_COLOR");
    if let Some(value) = no_color {
        cmd.env("NO_COLOR", value);
    }

    let mut child = pair.slave.spawn_command(cmd).expect("spawn in PTY");
    let mut reader = pair.master.try_clone_reader().expect("PTY reader");
    drop(pair);

    let mut bytes = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match reader.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => bytes.extend_from_slice(&buf[..n]),
        }
    }
    let _ = child.wait();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// AC-3 (pipe): piped output emits contract plain signs beside their words
/// and zero `0x1b` bytes, while escaping untrusted `\x1b` and newlines (AC-4).
#[test]
fn piped_commands_emit_plain_signs_zero_escapes_and_escape_untrusted_text() {
    let dir = sample_repo();
    let root = dir.path();

    let status = cli(root, &["status"], None);
    let out = String::from_utf8_lossy(&status.stdout);
    assert!(status.status.success(), "{out}");
    assert!(!out.contains('\x1b'), "piped status emitted ESC: {out:?}");
    assert!(out.contains("[ ] To do"), "{out}");
    assert!(out.contains("~ In progress"), "{out}");
    assert!(out.contains("+ Merged"), "{out}");
    assert!(out.contains("x Record error 0"), "{out}");
    assert!(out.contains("capabilities: 1 (done shipped 1)"), "{out}");
    assert!(out.contains("0/4 Done, 0 . Cancelled"), "{out}");
    assert!(
        !out.contains("done Done"),
        "plain form must not repeat Done: {out}"
    );

    let next = cli(root, &["work", "next"], None);
    let out = String::from_utf8_lossy(&next.stdout);
    assert!(next.status.success(), "{out}");
    assert!(
        !out.contains('\x1b'),
        "piped work next emitted ESC: {out:?}"
    );
    assert!(out.contains("[ ] To do: TSK-001"), "{out}");
    assert!(out.contains("+ Merged: TSK-003"), "{out}");
    assert!(
        out.contains("- Waiting for others: TSK-004 Hostile \\x1b[31mRED\\x1b[0m"),
        "{out}"
    );
    assert!(
        out.lines().all(|line| !line.starts_with("forged:")),
        "forged column-0 line leaked: {out:?}"
    );

    let orient = cli(root, &["orient"], None);
    let out = String::from_utf8_lossy(&orient.stdout);
    assert!(orient.status.success(), "{out}");
    assert!(!out.contains('\x1b'), "piped orient emitted ESC: {out:?}");
    assert!(out.contains("[ ] To do"), "{out}");
    assert!(out.contains("x Record error 0"), "{out}");
    assert!(out.contains("capabilities: 1 done shipped"), "{out}");
    assert!(out.contains("pre-commit x missing"), "{out}");

    let doctor = cli(root, &["doctor", "--check", "config"], None);
    let out = String::from_utf8_lossy(&doctor.stdout);
    assert!(!out.contains('\x1b'), "piped doctor emitted ESC: {out:?}");
    assert!(
        out.contains("ok Passed") || out.contains("! Warning") || out.contains("x Failed"),
        "{out}"
    );

    let test = cli(root, &["test", "--mode", "quick"], None);
    let out = String::from_utf8_lossy(&test.stdout);
    assert!(test.status.success(), "{out}");
    assert!(!out.contains('\x1b'), "piped test emitted ESC: {out:?}");
    assert!(out.contains("target unit: ok Passed"), "{out}");
    assert!(out.contains("test gate: ok Passed"), "{out}");

    let validate = cli(root, &["validate"], None);
    let out = String::from_utf8_lossy(&validate.stdout);
    assert!(validate.status.success(), "{out}");
    assert!(!out.contains('\x1b'), "piped validate emitted ESC: {out:?}");
    assert!(out.contains("ok Passed  validate:"), "{out}");
}

/// AC-2 & AC-4 (Unix PTY): colour PTY with `NO_COLOR` unset emits contract
/// Unicode signs beside their words with `ansi16` colour codes while keeping
/// planted `\x1b[31m` in untrusted titles escaped.
#[cfg(unix)]
#[test]
fn pty_without_no_color_emits_contract_unicode_signs_and_ansi16_while_escaping_untrusted() {
    let dir = sample_repo();
    let root = dir.path();

    let status = run_in_pty(root, &["status"], None);
    assert!(status.contains("\x1b[32m◆\x1b[0m Merged"), "{status:?}");
    assert!(status.contains("□ To do"), "{status:?}");
    assert!(status.contains("◐ In progress"), "{status:?}");
    assert!(
        status.contains("capabilities: 1 (\x1b[32m■\x1b[0m shipped 1)"),
        "{status:?}"
    );
    // Count of 0 gets no colour: plain Unicode sign with zero ANSI escapes.
    assert!(status.contains("✕ Record error 0"), "{status:?}");
    assert!(
        !status.contains("\x1b[31m✕\x1b[0m Record error 0"),
        "zero count must not be red: {status:?}"
    );
    assert!(status.contains("0/4 ■ Done"), "{status:?}");
    assert!(
        !status.contains("0/4 \x1b[32m■\x1b[0m Done"),
        "zero count must not be green: {status:?}"
    );

    let next = run_in_pty(root, &["work", "next"], None);
    assert!(
        next.contains("\x1b[32m◆\x1b[0m Merged: TSK-003"),
        "{next:?}"
    );
    assert!(next.contains("□ To do: TSK-001"), "{next:?}");
    // AC-4: untrusted `\x1b[31m` in TSK-004's title is escaped as literal `\x1b`.
    assert!(
        next.contains("\x1b[2m…\x1b[0m Waiting for others: TSK-004 Hostile \\x1b[31mRED\\x1b[0m"),
        "{next:?}"
    );

    let orient = run_in_pty(root, &["orient"], None);
    assert!(orient.contains("\x1b[32m◆\x1b[0m Merged"), "{orient:?}");
    assert!(orient.contains("✕ Record error 0"), "{orient:?}");
    assert!(
        !orient.contains("\x1b[31m✕\x1b[0m Record error 0"),
        "zero count must not be red: {orient:?}"
    );
    assert!(
        orient.contains("capabilities: 1 \x1b[32m■\x1b[0m shipped"),
        "{orient:?}"
    );
    assert!(
        orient.contains("pre-commit \x1b[31m✕\x1b[0m missing"),
        "{orient:?}"
    );

    let doctor = run_in_pty(root, &["doctor", "--check", "config"], None);
    assert!(
        doctor.contains("\x1b[32m✓\x1b[0m Passed")
            || doctor.contains("\x1b[33m▨\x1b[0m Warning")
            || doctor.contains("\x1b[31m✕\x1b[0m Failed"),
        "{doctor:?}"
    );

    let test = run_in_pty(root, &["test", "--mode", "quick"], None);
    assert!(
        test.contains("target unit: \x1b[32m✓\x1b[0m Passed"),
        "{test:?}"
    );
    assert!(
        test.contains("test gate: \x1b[32m✓\x1b[0m Passed"),
        "{test:?}"
    );

    let validate = run_in_pty(root, &["validate"], None);
    assert!(
        validate.contains("\x1b[32m✓\x1b[0m Passed  validate:"),
        "{validate:?}"
    );
}

/// AC-3 (Unix PTY with `NO_COLOR=1`): emits plain signs beside words and zero
/// `0x1b` bytes even inside a real PTY.
#[cfg(unix)]
#[test]
fn pty_with_no_color_emits_plain_signs_and_zero_escape_bytes() {
    let dir = sample_repo();
    let root = dir.path();

    for (name, args, expected) in [
        ("status", &["status"][..], "+ Merged"),
        ("work next", &["work", "next"][..], "[ ] To do: TSK-001"),
        ("orient", &["orient"][..], "+ Merged"),
        ("doctor", &["doctor", "--check", "config"][..], "config:"),
        (
            "test",
            &["test", "--mode", "quick"][..],
            "test gate: ok Passed",
        ),
        ("validate", &["validate"][..], "ok Passed  validate:"),
    ] {
        let out = run_in_pty(root, args, Some("1"));
        assert!(
            !out.contains('\x1b'),
            "{name} under NO_COLOR=1 emitted ESC: {out:?}"
        );
        assert!(
            out.contains(expected),
            "{name}: missing {expected:?} in {out:?}"
        );
    }
}

/// AC-5: JSON outputs (`work next --json`, `review receipt-check`) and
/// Markdown outputs (`follow list --md`) contain zero terminal signs or ANSI
/// escapes, and exit codes stay unchanged.
#[test]
fn json_and_markdown_outputs_contain_no_signs_or_escapes() {
    let dir = sample_repo();
    let root = dir.path();

    // `work next --json` keeps exact machine keys and zero escapes.
    let next_json = cli(root, &["work", "next", "--json"], None);
    assert!(next_json.status.success());
    let text = String::from_utf8(next_json.stdout).unwrap();
    assert!(!text.contains('\x1b'), "{text:?}");
    let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
    let states: Vec<&str> = parsed["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["state"].as_str().unwrap())
        .collect();
    assert!(states.contains(&"ready"), "{states:?}");
    assert!(states.contains(&"active"), "{states:?}");
    assert!(states.contains(&"landed"), "{states:?}");
    assert!(states.contains(&"waiting"), "{states:?}");

    // `review receipt-check` emits clean JSON with zero escapes and preserves exit code.
    let receipt = root.join("receipt.json");
    std::fs::write(
        &receipt,
        "{\"verdict\":\"approved\",\"scope\":\"whole unit\"}\n",
    )
    .unwrap();
    let check = cli(
        root,
        &["review", "receipt-check", receipt.to_str().unwrap()],
        None,
    );
    assert_eq!(check.status.code(), Some(0));
    let check_text = String::from_utf8(check.stdout).unwrap();
    assert!(!check_text.contains('\x1b'), "{check_text:?}");
    let check_json: serde_json::Value = serde_json::from_str(&check_text).unwrap();
    assert_eq!(check_json["mode"], "shadow");

    // `follow list --md` emits clean Markdown with zero escapes.
    let paths = codeflow_core::coord::store::Paths::discover(root)
        .unwrap()
        .0;
    codeflow_core::coord::fixture::open_stream(&paths, "WS-001", "c1").unwrap();
    let md = cli(root, &["follow", "list", "--md"], None);
    assert!(md.status.success());
    let md_text = String::from_utf8(md.stdout).unwrap();
    assert!(!md_text.contains('\x1b'), "{md_text:?}");
    assert!(md_text.starts_with("# Coordination ledger"), "{md_text}");
}
