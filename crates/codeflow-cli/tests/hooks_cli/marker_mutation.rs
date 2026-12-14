use super::{codeflow, init_repo, run_with_stdin, write_agent_policy};
use std::path::Path;
use std::process::Output;

const GUARDS: [&str; 2] = ["exec-guard", "git-guard"];
const RULE: &str = "policy rule security.agent_marker_mutation (block)";
const MESSAGE: &str = "This command removes or clears agent session markers.";
const REMEDY: &str = "Run the command with the harness environment intact.";
const RUN_2: &str = "env -u CLAUDECODE -u CLAUDE_CODE_ENTRYPOINT bash \
    /scratchpad/hook-probe.sh /scratch/b1-hookprobe /fixture/objects \
    /fixture/b1-head.bundle 2>&1 | grep -v -E '^hint:' | tail -60";

// Only the hook binary runs. The command under inspection is JSON data.
fn guard(root: &Path, name: &str, tool: &str, command: &str) -> Output {
    let payload = match tool {
        "run_terminal_command" => serde_json::json!({
            "hookEventName": "PreToolUse",
            "toolName": tool,
            "toolInput": { "command": command },
            "cwd": root,
        }),
        _ => serde_json::json!({
            "tool_name": tool,
            "tool_input": { "command": command },
            "cwd": root,
        }),
    };
    run_with_stdin(
        codeflow()
            .args(["hook", name, "--contract", "3"])
            .current_dir(root),
        &payload.to_string(),
    )
}

fn assert_denied(root: &Path, tool: &str, commands: &[&str]) {
    let mut failures = Vec::new();
    for name in GUARDS {
        for command in commands {
            let out = guard(root, name, tool, command);
            let stderr = String::from_utf8_lossy(&out.stderr);
            if out.status.code() != Some(2)
                || ![RULE, MESSAGE, REMEDY]
                    .iter()
                    .all(|text| stderr.contains(text))
            {
                failures.push(format!("{name} {command:?}: {} {stderr}", out.status));
            }
            if tool == "run_terminal_command" {
                let decision: serde_json::Value =
                    serde_json::from_slice(&out.stdout).unwrap_or_default();
                let reason = decision["reason"].as_str().unwrap_or_default();
                if decision["decision"] != "deny" || !reason.contains(RULE) {
                    failures.push(format!("{name} {command:?}: missing Grok deny decision"));
                }
            } else {
                assert!(out.stdout.is_empty(), "{name} {command:?}: {out:?}");
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn marker_mutation_refuses_run_2_on_both_guards() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path(), "main");
    assert_denied(dir.path(), "Bash", &[RUN_2]);
    assert_denied(dir.path(), "run_terminal_command", &[RUN_2]);
}

#[test]
fn marker_mutation_is_checked_before_policy_resolution() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path(), "main");
    write_agent_policy(dir.path(), "{");
    assert_denied(dir.path(), "Bash", &[RUN_2]);
}

#[test]
fn marker_mutation_refuses_posix_forms_on_both_guards() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path(), "main");
    assert_denied(
        dir.path(),
        "Bash",
        &[
            "unset CLAUDECODE",
            "unset -v CLAUDE_CODE_ENTRYPOINT",
            "CLAUDECODE= git commit",
            "export CLAUDECODE=",
            "env CLAUDECODE= git commit",
            "typeset CODEX_THREAD_ID=''",
            "declare CODEX_CI=",
            "env -i bash /scratchpad/hook-probe.sh",
            "env --ignore-environment bash /scratchpad/hook-probe.sh",
            "env - bash /scratchpad/hook-probe.sh",
            "export -n CLAUDECODE",
            "declare +x CODEX_SANDBOX",
            "env -u CODEX_SESSION_ID cargo test",
            "env --unset=GEMINI_CLI cargo test",
            "env --unset ANTIGRAVITY_AGENT cargo test",
            "echo ok && /usr/bin/env -u GROK_SESSION_ID cargo test",
            "command env -u ANTIGRAVITY_CONVERSATION_ID cargo test",
            "exec env -u ANTIGRAVITY_TRAJECTORY_ID cargo test",
            "env -u CODEX_SANDBOX_NETWORK_DISABLED cargo test",
            r#"env -u "$marker" cargo test"#,
            r#"unset -v "$marker""#,
        ],
    );
}

#[test]
fn marker_mutation_refuses_powershell_forms_on_both_guards() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path(), "main");
    assert_denied(
        dir.path(),
        "PowerShell",
        &[
            "Remove-Item Env:CLAUDECODE",
            "del Env:CODEX_THREAD_ID",
            "Clear-Item Env:GROK_SESSION_ID",
            "$env:CLAUDECODE = ''",
            "$env:GEMINI_CLI = $null",
        ],
    );
}

#[test]
fn marker_mutation_refuses_environment_changes_by_prefix_launchers() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path(), "feat/marker-test");
    assert_denied(
        dir.path(),
        "Bash",
        &[
            "(exec -c bash /fixture/probe.sh)",
            "exec -cl bash /fixture/probe.sh",
            "exec -ca name bash /fixture/probe.sh",
            "arch -d CLAUDECODE -d CLAUDE_CODE_ENTRYPOINT bash /fixture/probe.sh",
            "arch -e CLAUDECODE= bash /fixture/probe.sh",
        ],
    );
}

#[test]
fn marker_mutation_refuses_unresolved_and_split_env_options() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path(), "feat/marker-test");
    assert_denied(
        dir.path(),
        "Bash",
        &[
            r#"env "-${x:-u}" CLAUDECODE bash /fixture/probe.sh"#,
            r"env -S '-u\tCLAUDECODE\tbash /fixture/probe.sh'",
            r"env -S '-i\tbash /fixture/probe.sh'",
            r"env -S '${OPTIONS} bash /fixture/probe.sh'",
        ],
    );
}

#[test]
fn marker_mutation_refuses_unproven_assignments_and_arrays() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path(), "feat/marker-test");
    assert_denied(
        dir.path(),
        "Bash",
        &[
            r#"CLAUDECODE="${x:-}" bash /fixture/probe.sh"#,
            r#"CLAUDECODE="$EMPTY" bash /fixture/probe.sh"#,
            "CLAUDECODE=$(true) bash /fixture/probe.sh",
            r#"env CLAUDECODE="${x:-}" bash /fixture/probe.sh"#,
            r#"export CLAUDECODE="$EMPTY""#,
            r#"declare CLAUDECODE="$EMPTY""#,
            r#"typeset CLAUDECODE="$EMPTY""#,
            "CLAUDECODE=()",
            "declare -a CLAUDECODE=()",
            "declare -A CLAUDECODE=()",
        ],
    );
}

#[test]
fn marker_mutation_refuses_unsetting_elements_and_shadowing_markers() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path(), "feat/marker-test");
    assert_denied(
        dir.path(),
        "Bash",
        &[
            "unset 'CLAUDECODE[0]'",
            "unset 'CLAUDECODE[@]'",
            "unset 'CLAUDECODE[*]'",
            "f() { local CLAUDECODE; bash /fixture/probe.sh; }; f",
            r#"f() { local CLAUDECODE="$EMPTY"; bash /fixture/probe.sh; }; f"#,
        ],
    );
}

#[test]
fn marker_mutation_refuses_changes_inside_command_runners() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path(), "feat/marker-test");
    assert_denied(
        dir.path(),
        "Bash",
        &[
            "git rebase -x 'env -u CLAUDECODE bash /fixture/probe.sh' HEAD",
            "git bisect run env -u CLAUDECODE bash /fixture/probe.sh",
            "git submodule foreach 'unset CLAUDECODE; bash /fixture/probe.sh'",
            "echo /fixture/probe.sh | xargs env -u CLAUDECODE bash",
            r"find . -exec env -u CLAUDECODE bash {} \;",
        ],
    );
}

#[test]
fn marker_mutation_refuses_powershell_aliases_and_unresolved_operands() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path(), "feat/marker-test");
    assert_denied(
        dir.path(),
        "PowerShell",
        &[
            "$env:CLAUDECODE= ''",
            "$env:CLAUDECODE =''",
            "$env:CLAUDECODE= $null",
            "$env:CLAUDECODE =$null",
            "${env:CLAUDECODE} = ''",
            "ri Env:CLAUDECODE",
            "Set-Item Env:CLAUDECODE ''",
            "sc Env:CLAUDECODE $empty",
            "clc Env:CLAUDECODE",
            "Remove-Item Env:CLAUDE*",
            "Remove-Item Env:*",
            r#"Remove-Item "Env:$name""#,
            "$env:CLAUDECODE = $empty",
            "[Environment]::SetEnvironmentVariable('CLAUDECODE', $null)",
        ],
    );
}

#[test]
fn marker_mutation_refuses_powershell_changes_launched_from_bash() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path(), "feat/marker-test");
    assert_denied(
        dir.path(),
        "Bash",
        &["pwsh -c 'Remove-Item Env:CLAUDECODE; bash /fixture/probe.sh'"],
    );
}

#[test]
fn marker_mutation_allows_data_and_unrelated_edits_on_both_guards() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path(), "feat/marker-test");
    write_agent_policy(dir.path(), r#"{"git":{"root_checkout_commits":"off"}}"#);
    for name in GUARDS {
        for command in [
            "grep -F CLAUDECODE README.md",
            r#"echo "CLAUDECODE""#,
            r#"git commit -m "fix: check CLAUDECODE marker""#,
            "env FOO=bar cargo test",
            "arch -arm64 git status",
            "exec -a custom git status",
            "exec -- git status",
            r#"CLAUDECODE="$CLAUDECODE" git status"#,
            r#"env CLAUDECODE="${CLAUDECODE}" git status"#,
            "echo ok | xargs echo",
            r"find . -exec echo {} \;",
            "rm Env:CLAUDECODE",
            "unset MY_TEMP_VAR",
            "env -u HTTP_PROXY curl --version",
        ] {
            let out = guard(dir.path(), name, "Bash", command);
            let allowed = if name == "exec-guard" {
                super::line_allows(&out)
            } else {
                out.status.success()
            };
            assert!(allowed, "{name} {command:?}: {out:?}");
        }
    }
}
