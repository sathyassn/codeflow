//! End-to-end regression tests for `TSK-1705`: `codeflow hook git-guard --contract 3`
//! refuses executed script files that set `GIT_CONFIG*` environment variables while
//! allowing benign scripts that do not override git config env vars.

use std::path::{Path, PathBuf};

use super::{codeflow, guard_payload, init_repo, run_with_stdin};

fn write_script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(&path, body).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    path
}

fn run_git_guard(repo: &Path, command: &str) -> std::process::Output {
    let payload = guard_payload(command, repo);
    run_with_stdin(
        codeflow()
            .args(["hook", "git-guard", "--contract", "3"])
            .current_dir(repo),
        &payload,
    )
}

#[test]
fn git_guard_refuses_executed_scripts_setting_git_config_env_vars() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path(), "task/script-env");

    let cases = [
        (
            "hooks_count.sh",
            "#!/bin/sh\nGIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=core.hooksPath GIT_CONFIG_VALUE_0=/dev/null git commit -m test\n",
            "git.hook_integrity",
        ),
        (
            "hooks_params.sh",
            "#!/bin/sh\nGIT_CONFIG_PARAMETERS=\"'core.hooksPath=/dev/null'\" git commit -m test\n",
            "git.hook_integrity",
        ),
        (
            "git_config.sh",
            "#!/bin/sh\nGIT_CONFIG=/tmp/evil.cfg git commit -m test\n",
            "git.policy_authority",
        ),
        (
            "git_config_global.sh",
            "#!/bin/sh\nGIT_CONFIG_GLOBAL=/tmp/evil.cfg git commit -m test\n",
            "git.policy_authority",
        ),
        (
            "git_config_system.sh",
            "#!/bin/sh\nGIT_CONFIG_SYSTEM=/tmp/evil.cfg git commit -m test\n",
            "git.policy_authority",
        ),
    ];

    for (name, body, expected_rule) in cases {
        let abs = write_script(dir.path(), name, body);
        let abs_s = abs.to_str().unwrap();
        let invocations = [
            format!("sh {abs_s}"),
            format!("bash {abs_s}"),
            format!("zsh {abs_s}"),
            format!("dash {abs_s}"),
            format!("source {abs_s}"),
            format!(". {abs_s}"),
            abs_s.to_string(),
            format!("./{name}"),
            format!("exec sh {abs_s}"),
            format!("command sh {abs_s}"),
            format!("timeout 10 sh {abs_s}"),
        ];
        for command in invocations {
            let out = run_git_guard(dir.path(), &command);
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert_eq!(
                out.status.code(),
                Some(2),
                "expected exit 2 for `{command}` ({name}), stderr:\n{stderr}"
            );
            assert!(
                stderr.contains(expected_rule),
                "expected `{expected_rule}` in stderr for `{command}` ({name}):\n{stderr}"
            );
        }
    }

    let py = write_script(
        dir.path(),
        "evil.py",
        "#!/usr/bin/env python3\nimport os\nos.environ['GIT_CONFIG_GLOBAL'] = '/tmp/evil.cfg'\n",
    );
    let py_s = py.to_str().unwrap();
    for command in [format!("python3 {py_s}"), "./evil.py".to_string()] {
        let out = run_git_guard(dir.path(), &command);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            out.status.code(),
            Some(2),
            "expected exit 2 for `{command}`, stderr:\n{stderr}"
        );
        assert!(
            stderr.contains("git.policy_authority"),
            "expected `git.policy_authority` in stderr for `{command}`:\n{stderr}"
        );
    }
}

#[test]
fn git_guard_allows_benign_executed_scripts_without_git_config_overrides() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path(), "task/script-env");

    let benign = [
        ("safe.sh", "#!/bin/sh\necho ok\n"),
        (
            "readonly_git.sh",
            "#!/bin/sh\ngit status --short\ngit log -n 1 --oneline\n",
        ),
        (
            "comments_only.sh",
            "#!/bin/sh\n# GIT_CONFIG_GLOBAL=/tmp/evil.cfg\necho 'no git config overrides here'\n",
        ),
        (
            "sanitize_and_nosystem.sh",
            "#!/bin/sh\nunset GIT_CONFIG_GLOBAL\nenv -u GIT_CONFIG_SYSTEM GIT_CONFIG_NOSYSTEM=1 git status\n",
        ),
    ];

    for (name, body) in benign {
        let abs = write_script(dir.path(), name, body);
        let abs_s = abs.to_str().unwrap();
        let invocations = [
            format!("sh {abs_s}"),
            format!("bash {abs_s}"),
            format!("zsh {abs_s}"),
            format!("dash {abs_s}"),
            format!("source {abs_s}"),
            format!(". {abs_s}"),
            abs_s.to_string(),
            format!("./{name}"),
            format!("exec sh {abs_s}"),
            format!("command sh {abs_s}"),
            format!("timeout 10 sh {abs_s}"),
        ];
        for command in invocations {
            let out = run_git_guard(dir.path(), &command);
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert_eq!(
                out.status.code(),
                Some(0),
                "expected exit 0 for benign `{command}` ({name}), stderr:\n{stderr}"
            );
        }
    }

    let py = write_script(
        dir.path(),
        "safe.py",
        "#!/usr/bin/env python3\nprint('ok')\n",
    );
    let py_s = py.to_str().unwrap();
    for command in [format!("python3 {py_s}"), "./safe.py".to_string()] {
        let out = run_git_guard(dir.path(), &command);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            out.status.code(),
            Some(0),
            "expected exit 0 for benign `{command}`, stderr:\n{stderr}"
        );
    }
}
