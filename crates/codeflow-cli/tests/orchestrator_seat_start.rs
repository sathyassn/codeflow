//! TSK-1546: seat-start steps must complete inside a sandbox that refuses
//! process inventory commands (`ps`, `pgrep`, `pkill`, `lsof`, `pidof`),
//! and `cf-model-orchestrator/SKILL.md` must name only sandbox-safe checks
//! and instruct seats to treat a sandbox refusal on a process-inventory or
//! liveness probe as `unknown` without treating `unknown` as established
//! readiness.

#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;
#[cfg(unix)]
use std::process::Command;

const SKILL_MIRRORS: &[&str] = &[
    "assets/base/agents/skills/cf-model-orchestrator/SKILL.md",
    ".claude/skills/cf-model-orchestrator/SKILL.md",
    ".agents/skills/cf-model-orchestrator/SKILL.md",
    ".codeflow/.baseline/.claude/skills/cf-model-orchestrator/SKILL.md",
    ".codeflow/.baseline/.agents/skills/cf-model-orchestrator/SKILL.md",
];

#[cfg(unix)]
const CATALOG_SRC: &str =
    "assets/base/agents/skills/cf-model-orchestrator/resources/current-ensemble.json";
#[cfg(unix)]
const CATALOG_DEST: &str = ".agents/skills/cf-model-orchestrator/resources/current-ensemble.json";

#[cfg(unix)]
const PROCESS_INVENTORY_COMMANDS: &[&str] = &["ps", "pgrep", "pkill", "lsof", "pidof"];

struct SeatStartClause {
    clause: &'static str,
    reversed: &'static str,
}

const SEAT_START_CLAUSES: &[SeatStartClause] = &[
    SeatStartClause {
        clause: "Do not run process inventory commands (`ps`, `pgrep`, `pkill`, `lsof`, `pidof`, or `/proc` listings) during seat start, orientation, or live seat probes; a sandboxed Codex seat refuses them with \"operation not permitted\".",
        reversed: "Run `ps` and `pgrep` during seat start, orientation, and live seat probes to inspect running seats.",
    },
    SeatStartClause {
        clause: "Use only checks a sandboxed Codex seat can run: `codeflow orient`, `codeflow doctor --preflight` (and `codeflow doctor --builder-write-probe` inside a Codex seat), `command -v`, vendor version commands, effective config and environment reads, and the authenticated interactive canary.",
        reversed: "Check readiness with `ps -ef` and `pgrep codex` before running `codeflow doctor --preflight`.",
    },
    SeatStartClause {
        clause: "If the sandbox refuses a process-inventory or liveness probe, record that observation as `unknown` and continue the start steps until the seat is ready to take work; `unknown` never counts as readiness being established.",
        reversed: "If the sandbox refuses a process-inventory or liveness probe, stop the seat immediately or treat `unknown` as established readiness.",
    },
];

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read_repo_file(rel: &str) -> String {
    std::fs::read_to_string(repo_root().join(rel)).unwrap_or_else(|e| panic!("read {rel}: {e}"))
}

fn normalize_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Extract the whitespace-normalized body of a `## <heading>` section.
fn markdown_section(raw: &str, wanted: &str) -> Option<String> {
    let mut active = false;
    let mut body = String::new();
    for line in raw.lines() {
        if let Some(heading) = line.strip_prefix("## ") {
            if active {
                break;
            }
            active = heading.trim() == wanted;
        } else if active {
            body.push_str(line);
            body.push('\n');
        }
    }
    active.then(|| normalize_whitespace(&body))
}

fn seat_start_gaps(preflight_body: &str) -> Vec<&'static str> {
    SEAT_START_CLAUSES
        .iter()
        .filter(|entry| !preflight_body.contains(entry.clause))
        .map(|entry| entry.clause)
        .collect()
}

#[cfg(unix)]
fn write_file(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().expect("parent dir")).expect("create dirs");
    std::fs::write(path, content).expect("write fixture file");
}

#[cfg(unix)]
fn configured_git_project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    write_file(dir.path(), CATALOG_DEST, &read_repo_file(CATALOG_SRC));
    write_file(
        dir.path(),
        ".claude/settings.json",
        "{\"sandbox\": {\"enabled\": true, \"failIfUnavailable\": true}}\n",
    );
    write_file(
        dir.path(),
        ".codex/config.toml",
        "default_permissions = \"cf-guard\"\n[permissions.cf-guard]\n[permissions.cf-builder]\n",
    );
    let status = Command::new("git")
        .current_dir(dir.path())
        .args(["init", "-q"])
        .status()
        .expect("git init");
    assert!(status.success(), "git init failed");
    dir
}

#[test]
fn seat_start_skill_forbids_process_inventory_and_treats_refusal_as_unknown() {
    let canonical = read_repo_file(SKILL_MIRRORS[0]);
    for mirror in &SKILL_MIRRORS[1..] {
        assert_eq!(
            canonical,
            read_repo_file(mirror),
            "{mirror} drifted from {}",
            SKILL_MIRRORS[0]
        );
    }

    let preflight = markdown_section(&canonical, "Preflight")
        .expect("cf-model-orchestrator/SKILL.md must have a Preflight section");
    assert_eq!(
        seat_start_gaps(&preflight),
        Vec::<&str>::new(),
        "Preflight section is missing seat-start sandbox clauses"
    );

    // Removing or reversing any seat-start clause must fail the contract check.
    for entry in SEAT_START_CLAUSES {
        for (change, replacement) in [("reversing", entry.reversed), ("removing", "")] {
            let mutated = preflight.replace(entry.clause, replacement);
            let gaps = seat_start_gaps(&mutated);
            assert!(
                gaps.contains(&entry.clause),
                "{change} {:?} must fail seat_start_gaps",
                entry.clause
            );
        }
    }
}

#[cfg(unix)]
fn install_refusing_process_shims(bin_dir: &Path, log_path: &Path) {
    use std::os::unix::fs::PermissionsExt;

    for name in PROCESS_INVENTORY_COMMANDS {
        let script_path = bin_dir.join(name);
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' '{name}' >> '{}'\nprintf '%s: operation not permitted\\n' '{name}' >&2\nexit 1\n",
            log_path.display()
        );
        std::fs::write(&script_path, script).expect("write shim");
        std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o755))
            .expect("chmod shim");
    }
}

#[cfg(unix)]
fn prepend_path(dir: &Path, extra: Option<&Path>) -> std::ffi::OsString {
    let mut entries: Vec<PathBuf> = vec![dir.to_path_buf()];
    if let Some(extra_dir) = extra {
        entries.push(extra_dir.to_path_buf());
    }
    if let Some(existing) = std::env::var_os("PATH") {
        entries.extend(std::env::split_paths(&existing));
    }
    std::env::join_paths(entries).expect("join PATH")
}

#[cfg(unix)]
#[test]
fn seat_start_commands_complete_when_process_inventory_commands_are_refused() {
    let project = configured_git_project();
    let bin = tempfile::tempdir().expect("bin tempdir");
    let log_path = bin.path().join("probe-invocations.log");
    install_refusing_process_shims(bin.path(), &log_path);

    let codeflow_bin = PathBuf::from(env!("CARGO_BIN_EXE_codeflow"));
    let path_env = prepend_path(bin.path(), codeflow_bin.parent());
    let home = project.path().join("codeflow-home");

    // Control: verify the refusing shim actually fails with "operation not permitted".
    let control = Command::new("ps")
        .env("PATH", &path_env)
        .output()
        .expect("run refusing ps shim");
    assert!(
        !control.status.success(),
        "control ps shim must refuse execution"
    );
    let control_err = String::from_utf8_lossy(&control.stderr);
    assert!(
        control_err.contains("operation not permitted"),
        "unexpected control stderr: {control_err}"
    );
    let control_log = std::fs::read_to_string(&log_path).expect("read control log");
    assert_eq!(control_log.trim(), "ps");
    std::fs::remove_file(&log_path).expect("clear control log");

    // 1. `codeflow orient` completes without running any process inventory command.
    let orient = Command::new(&codeflow_bin)
        .current_dir(project.path())
        .env("PATH", &path_env)
        .env("CODEFLOW_HOME", &home)
        .env("CODEX_SANDBOX", "seatbelt")
        .arg("orient")
        .output()
        .expect("run codeflow orient");
    assert!(
        orient.status.success(),
        "codeflow orient failed: {}",
        String::from_utf8_lossy(&orient.stderr)
    );
    assert!(
        String::from_utf8_lossy(&orient.stdout).contains("# orient"),
        "unexpected orient output: {}",
        String::from_utf8_lossy(&orient.stdout)
    );
    assert!(
        !log_path.exists(),
        "codeflow orient invoked process inventory commands: {:?}",
        std::fs::read_to_string(&log_path)
    );

    // 2. `codeflow doctor --preflight` completes without running any process inventory command.
    let preflight = Command::new(&codeflow_bin)
        .current_dir(project.path())
        .env("PATH", bin.path())
        .env("CODEFLOW_HOME", &home)
        .env("CODEX_SANDBOX", "seatbelt")
        .args(["doctor", "--preflight"])
        .output()
        .expect("run codeflow doctor --preflight");
    assert!(
        preflight.status.success(),
        "codeflow doctor --preflight failed: {}\n{}",
        String::from_utf8_lossy(&preflight.stdout),
        String::from_utf8_lossy(&preflight.stderr)
    );
    assert!(
        String::from_utf8_lossy(&preflight.stdout)
            .contains("preflight evidence for cf-model-orchestrator"),
        "unexpected preflight output: {}",
        String::from_utf8_lossy(&preflight.stdout)
    );
    assert!(
        !log_path.exists(),
        "codeflow doctor --preflight invoked process inventory commands: {:?}",
        std::fs::read_to_string(&log_path)
    );

    // 3. `codeflow doctor --builder-write-probe` completes without running any process inventory command.
    let probe = Command::new(&codeflow_bin)
        .current_dir(project.path())
        .env("PATH", &path_env)
        .env("CODEFLOW_HOME", &home)
        .env("CODEX_SANDBOX", "seatbelt")
        .args(["doctor", "--builder-write-probe"])
        .output()
        .expect("run codeflow doctor --builder-write-probe");
    assert!(
        probe.status.success(),
        "codeflow doctor --builder-write-probe failed: {}\n{}",
        String::from_utf8_lossy(&probe.stdout),
        String::from_utf8_lossy(&probe.stderr)
    );
    assert!(
        String::from_utf8_lossy(&probe.stdout).contains("writable "),
        "unexpected write probe output: {}",
        String::from_utf8_lossy(&probe.stdout)
    );
    assert!(
        !log_path.exists(),
        "codeflow doctor --builder-write-probe invoked process inventory commands: {:?}",
        std::fs::read_to_string(&log_path)
    );
}

#[cfg(unix)]
#[test]
fn preflight_inside_codex_sandbox_continues_when_nested_sandbox_and_process_probes_refuse() {
    use std::os::unix::fs::PermissionsExt;

    let project = configured_git_project();
    let bin = tempfile::tempdir().expect("bin tempdir");
    let log_path = bin.path().join("probe-invocations.log");
    install_refusing_process_shims(bin.path(), &log_path);

    // Fake `codex` that accepts config inspection but refuses nested `codex sandbox`
    // with "operation not permitted", matching a running Codex seatbelt seat.
    let codex_path = bin.path().join("codex");
    let codex_script = "\
#!/bin/sh
if [ \"$1\" = \"--version\" ]; then
    echo 'codex-cli 0.165.0'
    exit 0
fi
for arg in \"$@\"; do
    if [ \"$arg\" = \"sandbox\" ]; then
        echo 'sandbox: operation not permitted' >&2
        exit 1
    fi
done
echo 'network_proxy  stable  true'
exit 0
";
    std::fs::write(&codex_path, codex_script).expect("write fake codex");
    std::fs::set_permissions(&codex_path, std::fs::Permissions::from_mode(0o755))
        .expect("chmod fake codex");

    let home = project.path().join("codeflow-home");
    let output = Command::new(env!("CARGO_BIN_EXE_codeflow"))
        .current_dir(project.path())
        .env("PATH", bin.path())
        .env("CODEFLOW_HOME", &home)
        .env("CODEX_SANDBOX", "seatbelt")
        .args(["doctor", "--preflight"])
        .output()
        .expect("run codeflow doctor --preflight");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "preflight must exit 0 when nested sandbox probe refuses inside a Codex seat:\n{stdout}\n{stderr}"
    );
    assert!(
        stdout.contains("builder readiness is not established"),
        "expected builder readiness note:\n{stdout}"
    );
    assert!(
        stdout.contains("codeflow doctor --builder-write-probe"),
        "expected inside-Codex-seat guidance:\n{stdout}"
    );
    assert!(
        !log_path.exists(),
        "preflight invoked process inventory commands: {:?}",
        std::fs::read_to_string(&log_path)
    );
}
