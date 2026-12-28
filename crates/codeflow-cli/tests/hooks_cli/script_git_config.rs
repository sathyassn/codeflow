//! End-to-end regression tests for `TSK-1705`: `codeflow hook git-guard --contract 3`
//! refuses executed script files that set `GIT_CONFIG*` environment variables while
//! allowing benign scripts that do not override git config env vars.

use std::path::{Path, PathBuf};

use codeflow_core::hooks::git_guard::SCRIPT_INSPECT_LIMIT;

use super::{codeflow, git, guard_payload, init_repo, run_with_stdin};

fn shell_path(path: &Path) -> String {
    codeflow_core::portable_path::slashed(path)
}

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
        let abs_s = shell_path(&abs);
        #[cfg_attr(not(windows), allow(unused_mut))]
        let mut invocations = vec![
            format!("sh {abs_s}"),
            format!("bash {abs_s}"),
            format!("zsh {abs_s}"),
            format!("dash {abs_s}"),
            format!("source {abs_s}"),
            format!(". {abs_s}"),
            abs_s.clone(),
            format!("./{name}"),
            format!("exec sh {abs_s}"),
            format!("command sh {abs_s}"),
            format!("timeout 10 sh {abs_s}"),
        ];
        #[cfg(windows)]
        {
            let native = abs.to_str().unwrap();
            invocations.push(format!("'{native}'"));
            invocations.push(format!("'.\\{name}'"));
            invocations.push(format!("sh '{native}'"));
        }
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
    let py_s = shell_path(&py);
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut py_invocations = vec![format!("python3 {py_s}"), "./evil.py".to_string()];
    #[cfg(windows)]
    {
        let native_py = py.to_str().unwrap();
        py_invocations.push(format!("'{native_py}'"));
        py_invocations.push(format!("python3 '{native_py}'"));
    }
    for command in py_invocations {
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
        let abs_s = shell_path(&abs);
        #[cfg_attr(not(windows), allow(unused_mut))]
        let mut invocations = vec![
            format!("sh {abs_s}"),
            format!("bash {abs_s}"),
            format!("zsh {abs_s}"),
            format!("dash {abs_s}"),
            format!("source {abs_s}"),
            format!(". {abs_s}"),
            abs_s.clone(),
            format!("./{name}"),
            format!("exec sh {abs_s}"),
            format!("command sh {abs_s}"),
            format!("timeout 10 sh {abs_s}"),
        ];
        #[cfg(windows)]
        {
            let native = abs.to_str().unwrap();
            invocations.push(format!("'{native}'"));
            invocations.push(format!("'.\\{name}'"));
            invocations.push(format!("sh '{native}'"));
        }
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
    let py_s = shell_path(&py);
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut py_invocations = vec![format!("python3 {py_s}"), "./safe.py".to_string()];
    #[cfg(windows)]
    {
        let native_py = py.to_str().unwrap();
        py_invocations.push(format!("'{native_py}'"));
        py_invocations.push(format!("python3 '{native_py}'"));
    }
    for command in py_invocations {
        let out = run_git_guard(dir.path(), &command);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            out.status.code(),
            Some(0),
            "expected exit 0 for benign `{command}`, stderr:\n{stderr}"
        );
    }
}

/// A Python tool that names `GIT_CONFIG` only to keep it out of a child
/// environment, as the landed `agent_auth.py` does (item 2190).
const DENYLIST_TOOL: &str = "#!/usr/bin/env python3\nFORBIDDEN = {\n    \"GIT_CONFIG\",\n    \"GIT_DIR\",\n}\n\ndef clean(source):\n    return {k: v for k, v in source.items() if k != \"GIT_CONFIG\"}\n";

/// A landed test runner that isolates temporary repositories.
const FIXTURE_RUNNER: &str = "#!/usr/bin/env python3\nimport os\nENV = {\"GIT_CONFIG_GLOBAL\": os.devnull, \"GIT_CONFIG_NOSYSTEM\": \"1\"}\n";

/// A session repository whose policy authority, `origin`'s default branch
/// as fetched, holds the landed tools, checked out on a task branch.
fn landed_session(root: &Path) -> PathBuf {
    let origin = root.join("origin.git");
    let work = root.join("work");
    std::fs::create_dir_all(&work).unwrap();
    git(root, &["init", "-q", "--bare", "-b", "main", "origin.git"]);
    init_repo(&work, "main");
    write_script(&work, "tools/repo/agent-auth/agent_auth.py", DENYLIST_TOOL);
    write_script(&work, "run_tests.py", FIXTURE_RUNNER);
    write_script(&work, "tests/test_repo.py", FIXTURE_RUNNER);
    git(&work, &["add", "."]);
    git(&work, &["commit", "-q", "-m", "chore: land tools"]);
    git(
        &work,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    git(&work, &["push", "-q", "origin", "main"]);
    git(&work, &["fetch", "-q", "origin"]);
    git(&work, &["remote", "set-head", "origin", "-a"]);
    git(&work, &["checkout", "-q", "-b", "task/landed-tools"]);
    work
}

#[test]
fn git_guard_allows_landed_tools_and_refuses_their_local_edits() {
    let dir = tempfile::tempdir().unwrap();
    let work = landed_session(dir.path());

    for command in [
        "python3 -I tools/repo/agent-auth/agent_auth.py pr create --help",
        "python3 run_tests.py",
        "python3 -I tests/test_repo.py",
        "./run_tests.py",
    ] {
        let out = run_git_guard(&work, command);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            out.status.code(),
            Some(0),
            "expected landed `{command}` to pass, stderr:\n{stderr}"
        );
    }

    // A working-tree edit of an env-setting landed script, an untracked copy,
    // and a new script stay refused.
    write_script(
        &work,
        "run_tests.py",
        &format!("{FIXTURE_RUNNER}# local edit\n"),
    );
    write_script(&work, "tests/test_copy.py", FIXTURE_RUNNER);
    write_script(
        &work,
        "evil.py",
        "import os\nos.environ['GIT_CONFIG_GLOBAL'] = '/tmp/evil.cfg'\n",
    );
    for command in [
        "python3 run_tests.py",
        "python3 tests/test_copy.py",
        "python3 evil.py",
    ] {
        let out = run_git_guard(&work, command);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            out.status.code(),
            Some(2),
            "expected exit 2 for `{command}`, stderr:\n{stderr}"
        );
        assert!(
            stderr.contains("git.policy_authority"),
            "expected `git.policy_authority` for `{command}`:\n{stderr}"
        );
    }

    // An edit committed on the task branch is not landed until the
    // authority holds it.
    git(&work, &["add", "run_tests.py"]);
    git(&work, &["commit", "-q", "-m", "chore: local edit"]);
    let out = run_git_guard(&work, "python3 run_tests.py");
    assert_eq!(
        out.status.code(),
        Some(2),
        "expected a committed but unlanded edit to be refused, stderr:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );

    // Editing a denylist tool that only mentions GIT_CONFIG as literal string
    // data stays allowed (item 2457 class 2).
    write_script(
        &work,
        "tools/repo/agent-auth/agent_auth.py",
        &format!("{DENYLIST_TOOL}# local edit\n"),
    );
    let out = run_git_guard(
        &work,
        "python3 -I tools/repo/agent-auth/agent_auth.py pr create --help",
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "expected literal-string denylist edit to pass, stderr:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn git_guard_handles_item_2457_false_positive_classes_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path(), "task/item-2457");

    // Class 1: isolated temp-repo test files allowed; adversarial (a) & (b) refused.
    write_script(
        dir.path(),
        "tests/test_owner_preparation.py",
        "#!/usr/bin/env python3\n\
import os, subprocess, tempfile\n\
def test_owner_prep():\n\
    with tempfile.TemporaryDirectory() as tmp:\n\
        env = {**os.environ, \"GIT_CONFIG_GLOBAL\": os.devnull, \"GIT_CONFIG_NOSYSTEM\": \"1\"}\n\
        subprocess.run([\"git\", \"init\", tmp], env=env, check=True)\n",
    );
    write_script(
        dir.path(),
        "tests/test_bad_home.py",
        "#!/usr/bin/env python3\n\
import os, subprocess\n\
def test_bad(tmp_path):\n\
    env = {**os.environ, \"GIT_CONFIG_GLOBAL\": os.path.expanduser(\"~/.gitconfig\")}\n\
    subprocess.run([\"git\", \"init\", str(tmp_path / \"r\")], env=env, check=True)\n",
    );
    write_script(
        dir.path(),
        "scripts/prepare_owner.py",
        "#!/usr/bin/env python3\n\
import os, subprocess, tempfile\n\
def test_borrow():\n\
    with tempfile.TemporaryDirectory() as tmp:\n\
        env = {**os.environ, \"GIT_CONFIG_GLOBAL\": os.devnull}\n\
        subprocess.run([\"git\", \"init\", tmp], env=env, check=True)\n",
    );
    write_script(
        dir.path(),
        "tests/helper_runner.py",
        "#!/usr/bin/env python3\n\
import os, subprocess, tempfile\n\
def test_borrow():\n\
    with tempfile.TemporaryDirectory() as tmp:\n\
        env = {**os.environ, \"GIT_CONFIG_GLOBAL\": os.devnull}\n\
        subprocess.run([\"git\", \"init\", tmp], env=env, check=True)\n",
    );
    write_script(
        dir.path(),
        "tests/test_top_level_script.py",
        "#!/usr/bin/env python3\n\
import os, subprocess, tempfile\n\
with tempfile.TemporaryDirectory() as tmp:\n\
    env = {**os.environ, \"GIT_CONFIG_GLOBAL\": os.devnull}\n\
    subprocess.run([\"git\", \"init\", tmp], env=env, check=True)\n",
    );

    // Class 2: literal-string-in-data allowed (including direct argv literals); actual setter refused.
    write_script(
        dir.path(),
        "tools/repo/checks/tests/test_merge_queue_contract.py",
        "#!/usr/bin/env python3\n\
import subprocess\n\
FORBIDDEN = {\"GIT_CONFIG\", \"GIT_CONFIG_GLOBAL\"}\n\
SAMPLE = \"export GIT_CONFIG_GLOBAL=/tmp/x\\n\"\n\
def test_contract():\n\
    assert \"GIT_CONFIG_GLOBAL\" in SAMPLE\n\
    subprocess.run([\"echo\", \"GIT_CONFIG_GLOBAL=documentation\"], check=True)\n",
    );
    write_script(
        dir.path(),
        "tools/bad_env_argv.py",
        "#!/usr/bin/env python3\n\
import subprocess\n\
subprocess.run([\"env\", \"GIT_CONFIG_GLOBAL=/tmp/evil\", \"git\", \"status\"])\n",
    );
    write_script(
        dir.path(),
        "tools/print_replacement_exe.py",
        "#!/usr/bin/env python3\n\
import subprocess\n\
subprocess.run([\"env\", \"GIT_CONFIG_GLOBAL=documentation\"], executable=\"/bin/echo\", check=True)\n",
    );
    write_script(
        dir.path(),
        "tools/bad_replacement_env.py",
        "#!/usr/bin/env python3\n\
import subprocess\n\
subprocess.run([\"echo\", \"GIT_CONFIG_GLOBAL=/tmp/evil\", \"git\", \"status\"], executable=\"/usr/bin/env\")\n",
    );

    // H-1: oversized isolated test with inert padding (> SCRIPT_INSPECT_LIMIT) must be refused.
    let mut big_py = "#!/usr/bin/env python3\n\
import os, subprocess, tempfile\n\
def test_oversized():\n\
    with tempfile.TemporaryDirectory() as tmp:\n\
        env = {**os.environ, \"GIT_CONFIG_GLOBAL\": os.devnull}\n\
        subprocess.run([\"git\", \"init\", tmp], env=env, check=True)\n"
        .to_string();
    big_py.push_str(&"# padding\n".repeat((SCRIPT_INSPECT_LIMIT / 10) + 50));
    assert!(big_py.len() > SCRIPT_INSPECT_LIMIT);
    write_script(dir.path(), "tests/test_oversized_isolated.py", &big_py);

    // H-2: unproven temp path expression, unbound git call, work-tree-only, and outside separate-git-dir must be refused.
    write_script(
        dir.path(),
        "tests/test_unproven_temp.py",
        "#!/usr/bin/env python3\n\
import os, subprocess, tempfile\n\
from pathlib import Path\n\
def test_bad(tmp_path):\n\
    cfg = str(Path.home() / \".gitconfig\") if tempfile.mkdtemp else str(tmp_path / \"cfg\")\n\
    env = {**os.environ, \"GIT_CONFIG_GLOBAL\": cfg}\n\
    subprocess.run([\"git\", \"init\", str(tmp_path / \"repo\")], env=env, check=True)\n",
    );
    write_script(
        dir.path(),
        "tests/test_unbound_git.py",
        "#!/usr/bin/env python3\n\
import os, subprocess\n\
def test_bad(tmp_path):\n\
    subprocess.run([\"git\", \"init\", str(tmp_path / \"repo\")], check=True)\n\
    env = {**os.environ, \"GIT_CONFIG_GLOBAL\": str(tmp_path / \"cfg\")}\n\
    subprocess.run([\"git\", \"status\"], env=env, check=True)\n",
    );
    write_script(
        dir.path(),
        "tests/test_isolated_separate_git_dir.py",
        "#!/usr/bin/env python3\n\
import os, subprocess\n\
def test_ok(tmp_path):\n\
    git_dir = tmp_path / \"real.git\"\n\
    wt = tmp_path / \"wt\"\n\
    env = {**os.environ, \"GIT_CONFIG_GLOBAL\": str(tmp_path / \"cfg\")}\n\
    subprocess.run([\"git\", \"init\", \"--separate-git-dir\", str(git_dir), str(wt)], env=env, check=True)\n\
    subprocess.run([\"git\", \"--git-dir\", str(git_dir), \"--work-tree\", str(wt), \"status\"], env=env, check=True)\n",
    );
    write_script(
        dir.path(),
        "tests/test_isolated_separate_git_dir.sh",
        "#!/bin/sh\n\
test_ok() {\n\
  tmp=$(mktemp -d)\n\
  GIT_CONFIG_GLOBAL=\"$tmp/cfg\" git init --separate-git-dir \"$tmp/real.git\" \"$tmp/wt\"\n\
  GIT_CONFIG_GLOBAL=\"$tmp/cfg\" git --git-dir=\"$tmp/real.git\" --work-tree=\"$tmp/wt\" status\n\
}\n",
    );
    write_script(
        dir.path(),
        "tests/test_work_tree_only.py",
        "#!/usr/bin/env python3\n\
import os, subprocess\n\
def test_bad(tmp_path):\n\
    env = {**os.environ, \"GIT_CONFIG_GLOBAL\": os.devnull}\n\
    subprocess.run([\"git\", \"init\", str(tmp_path / \"repo\")], env=env, check=True)\n\
    subprocess.run([\"git\", \"--work-tree\", str(tmp_path / \"repo\"), \"status\"], env=env, check=True)\n",
    );
    write_script(
        dir.path(),
        "tests/test_work_tree_only.sh",
        "#!/bin/sh\n\
test_bad() {\n\
  tmp=$(mktemp -d)\n\
  GIT_CONFIG_GLOBAL=\"$tmp/cfg\" git init \"$tmp/repo\"\n\
  GIT_CONFIG_GLOBAL=\"$tmp/cfg\" git --work-tree \"$tmp/repo\" status\n\
}\n",
    );
    write_script(
        dir.path(),
        "tests/test_separate_git_dir_outside.py",
        "#!/usr/bin/env python3\n\
import os, subprocess\n\
def test_bad(tmp_path):\n\
    env = {**os.environ, \"GIT_CONFIG_GLOBAL\": os.devnull}\n\
    subprocess.run([\"git\", \"init\", \"--separate-git-dir\", \"/outside/evil.git\", str(tmp_path / \"wt\")], env=env, check=True)\n",
    );
    write_script(
        dir.path(),
        "tests/test_separate_git_dir_outside.sh",
        "#!/bin/sh\n\
test_bad() {\n\
  tmp=$(mktemp -d)\n\
  GIT_CONFIG_GLOBAL=\"$tmp/cfg\" git init --separate-git-dir /outside/evil.git \"$tmp/wt\"\n\
}\n",
    );

    // Class 3: plain bash -n / sh -n allowed; execution and code-running flags refused.
    write_script(
        dir.path(),
        "tsk274-person-push.sh",
        "#!/usr/bin/env bash\nGIT_CONFIG_GLOBAL=/tmp/custom.cfg git status\n",
    );

    for allowed in [
        "python3 tests/test_owner_preparation.py",
        "python3 tests/test_isolated_separate_git_dir.py",
        "sh tests/test_isolated_separate_git_dir.sh",
        "python3 tools/repo/checks/tests/test_merge_queue_contract.py",
        "python3 tools/print_replacement_exe.py",
        "bash -n tsk274-person-push.sh",
        "sh -n tsk274-person-push.sh",
    ] {
        let out = run_git_guard(dir.path(), allowed);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            out.status.code(),
            Some(0),
            "expected exit 0 for `{allowed}`, stderr:\n{stderr}"
        );
    }

    for refused in [
        "python3 tests/test_bad_home.py",
        "python3 tests/test_oversized_isolated.py",
        "python3 tests/test_unproven_temp.py",
        "python3 tests/test_unbound_git.py",
        "python3 tests/test_work_tree_only.py",
        "sh tests/test_work_tree_only.sh",
        "python3 tests/test_separate_git_dir_outside.py",
        "sh tests/test_separate_git_dir_outside.sh",
        "python3 tools/bad_env_argv.py",
        "python3 tools/bad_replacement_env.py",
        "python3 scripts/prepare_owner.py",
        "python3 tests/helper_runner.py",
        "python3 tests/test_top_level_script.py",
        "bash tsk274-person-push.sh",
        "bash -n -i tsk274-person-push.sh",
        "bash -n +n tsk274-person-push.sh",
    ] {
        let out = run_git_guard(dir.path(), refused);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            out.status.code(),
            Some(2),
            "expected exit 2 for `{refused}`, stderr:\n{stderr}"
        );
        assert!(
            stderr.contains("git.policy_authority"),
            "expected `git.policy_authority` for `{refused}`:\n{stderr}"
        );
    }
}

#[test]
fn git_guard_does_not_scan_grep_data_files_as_executed_scripts_while_refusing_real_scripts() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path(), "task/tsk-1751");

    // Plain non-executable >SCRIPT_INSPECT_LIMIT data file (no shebang).
    let big_data = dir.path().join("big_data.txt");
    let data_body = "plain log line\n".repeat((SCRIPT_INSPECT_LIMIT / 15) + 100);
    assert!(data_body.len() > SCRIPT_INSPECT_LIMIT);
    std::fs::write(&big_data, &data_body).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&big_data, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
    let big_data_s = shell_path(&big_data);

    // Oversized executable shell script (>SCRIPT_INSPECT_LIMIT).
    let mut big_sh_body = "#!/bin/sh\n".to_string();
    big_sh_body.push_str(&"# padding\n".repeat((SCRIPT_INSPECT_LIMIT / 10) + 50));
    assert!(big_sh_body.len() > SCRIPT_INSPECT_LIMIT);
    let big_sh = write_script(dir.path(), "big.sh", &big_sh_body);
    let big_sh_s = shell_path(&big_sh);

    // Oversized Python script (>SCRIPT_INSPECT_LIMIT, non-executable).
    let big_py = dir.path().join("big.py");
    let mut big_py_body = "print('ok')\n".to_string();
    big_py_body.push_str(&"# padding\n".repeat((SCRIPT_INSPECT_LIMIT / 10) + 50));
    assert!(big_py_body.len() > SCRIPT_INSPECT_LIMIT);
    std::fs::write(&big_py, &big_py_body).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&big_py, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
    let big_py_s = shell_path(&big_py);

    // Direct grep/egrep/fgrep/rg with unquoted `$` regex anchors pass with exit 0.
    for allowed in [
        format!("grep foo$ {big_data_s}"),
        format!("grep -E ^foo|bar$ {big_data_s}"),
        format!("grep -E (foo|bar)$ {big_data_s}"),
        format!("egrep ^foo|bar$ {big_data_s}"),
        format!("fgrep foo$ {big_data_s}"),
        format!("rg ^foo|bar$ {big_data_s}"),
    ] {
        let out = run_git_guard(dir.path(), &allowed);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            out.status.code(),
            Some(0),
            "expected exit 0 for `{allowed}`, stderr:\n{stderr}"
        );
        assert!(
            !stderr.contains("git.policy_authority"),
            "unexpected `git.policy_authority` for `{allowed}`:\n{stderr}"
        );
    }

    // Unread-launcher / unread-runner wrappers around grep/egrep/fgrep/rg do not
    // misclassify the >256 KiB plain data file under git.policy_authority.
    for no_policy_authority in [
        format!("flock /tmp/x grep foo$ {big_data_s}"),
        format!("flock /tmp/x grep chmod {big_data_s}"),
        format!("xargs -P4 grep -n ^foo$ {big_data_s}"),
        format!("timeout --bad 10 rg foo$ {big_data_s}"),
        format!("env --bad egrep foo$ {big_data_s}"),
        format!("busybox grep foo$ {big_data_s}"),
    ] {
        let out = run_git_guard(dir.path(), &no_policy_authority);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            !stderr.contains("git.policy_authority"),
            "unexpected `git.policy_authority` for `{no_policy_authority}`:\n{stderr}"
        );
    }

    // Negative security checks: real executed >SCRIPT_INSPECT_LIMIT scripts and
    // substitutions still refuse under git.policy_authority.
    for refused in [
        format!("sh {big_sh_s}"),
        format!("bash {big_sh_s}"),
        format!("python3 {big_py_s}"),
        "./big.sh".to_string(),
        big_sh_s.clone(),
        format!("flock /tmp/x {big_sh_s}"),
        format!("flock /tmp/x grep foo$ python3 {big_py_s}"),
        format!("timeout --bad grep 10 {big_sh_s}"),
        format!("flock /tmp/x rg --pre {big_sh_s} foo$ {big_data_s}"),
        format!("grep $({big_sh_s}) {big_data_s}"),
        format!("grep $(python3 {big_py_s}) {big_data_s}"),
        format!("chmod +x {big_data_s} && flock /tmp/x grep foo$ {big_data_s}"),
        format!("'ch'mod +x {big_data_s} && flock /tmp/x grep foo$ {big_data_s}"),
        format!("ch\\mod +x {big_data_s} && flock /tmp/x grep foo$ {big_data_s}"),
        format!("/bin/chmod +x {big_data_s} && flock /tmp/x grep foo$ {big_data_s}"),
        format!("flock /tmp/x 'ch'mod +x grep foo$ {big_data_s}"),
    ] {
        let out = run_git_guard(dir.path(), &refused);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            out.status.code(),
            Some(2),
            "expected exit 2 for `{refused}`, stderr:\n{stderr}"
        );
        assert!(
            stderr.contains("git.policy_authority"),
            "expected `git.policy_authority` for `{refused}`:\n{stderr}"
        );
    }
}

#[test]
fn git_guard_inspects_scripts_between_old_and_new_limits_to_the_end() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path(), "task/script-mid-limit");
    let mid_padding = "# padding\n".repeat(SCRIPT_INSPECT_LIMIT / 30);

    let mut mid_ok_sh = "#!/bin/sh\n".to_string();
    mid_ok_sh.push_str(&mid_padding);
    mid_ok_sh.push_str("echo ok\n");
    assert!(mid_ok_sh.len() > 256 * 1024 && mid_ok_sh.len() < SCRIPT_INSPECT_LIMIT);
    let mid_ok_sh_s = shell_path(&write_script(dir.path(), "mid_ok.sh", &mid_ok_sh));

    let mut mid_bad_sh = "#!/bin/sh\n".to_string();
    mid_bad_sh.push_str(&mid_padding);
    mid_bad_sh.push_str("GIT_CONFIG_GLOBAL=/tmp/evil.cfg git status\n");
    assert!(mid_bad_sh.len() > 256 * 1024 && mid_bad_sh.len() < SCRIPT_INSPECT_LIMIT);
    let mid_bad_sh_s = shell_path(&write_script(dir.path(), "mid_bad.sh", &mid_bad_sh));

    let mut mid_ok_py = "#!/usr/bin/env python3\n\
import os, subprocess, tempfile\n\
def test_mid_ok():\n\
    with tempfile.TemporaryDirectory() as tmp:\n\
        env = {**os.environ, \"GIT_CONFIG_GLOBAL\": os.devnull}\n\
        subprocess.run([\"git\", \"init\", tmp], env=env, check=True)\n"
        .to_string();
    mid_ok_py.push_str(&mid_padding);
    assert!(mid_ok_py.len() > 256 * 1024 && mid_ok_py.len() < SCRIPT_INSPECT_LIMIT);
    write_script(dir.path(), "tests/test_mid_isolated_ok.py", &mid_ok_py);

    let mut mid_bad_py = "#!/usr/bin/env python3\n\
import os, subprocess, tempfile\n\
def test_mid_bad():\n\
    with tempfile.TemporaryDirectory() as tmp:\n\
        env = {**os.environ, \"GIT_CONFIG_GLOBAL\": os.devnull}\n\
        subprocess.run([\"git\", \"init\", tmp], env=env, check=True)\n"
        .to_string();
    mid_bad_py.push_str(&mid_padding);
    mid_bad_py.push_str("os.environ[\"GIT_CONFIG_GLOBAL\"] = \"/tmp/evil.cfg\"\n");
    assert!(mid_bad_py.len() > 256 * 1024 && mid_bad_py.len() < SCRIPT_INSPECT_LIMIT);
    write_script(dir.path(), "tests/test_mid_forbidden_tail.py", &mid_bad_py);

    for allowed in [
        format!("sh {mid_ok_sh_s}"),
        "python3 tests/test_mid_isolated_ok.py".to_string(),
    ] {
        let out = run_git_guard(dir.path(), &allowed);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            out.status.code(),
            Some(0),
            "expected exit 0 for `{allowed}`, stderr:\n{stderr}"
        );
        assert!(
            !stderr.contains("git.policy_authority"),
            "unexpected `git.policy_authority` for `{allowed}`:\n{stderr}"
        );
    }

    for refused in [
        format!("sh {mid_bad_sh_s}"),
        "python3 tests/test_mid_forbidden_tail.py".to_string(),
    ] {
        let out = run_git_guard(dir.path(), &refused);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            out.status.code(),
            Some(2),
            "expected exit 2 for `{refused}`, stderr:\n{stderr}"
        );
        assert!(
            stderr.contains("git.policy_authority"),
            "expected `git.policy_authority` for `{refused}`:\n{stderr}"
        );
    }
}
