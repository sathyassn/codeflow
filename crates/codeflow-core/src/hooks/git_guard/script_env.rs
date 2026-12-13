//! Inspect executed script files for per-process `GIT_CONFIG*` environment
//! variable overrides (`TSK-1705`).
//!
//! Direct command-line `GIT_CONFIG*` overrides are caught on the outer command
//! line, but executing a script file (`sh /path/to/script.sh`, `bash ...`,
//! `zsh ...`, `dash ...`, `source`/`.`, or a direct executable path) that sets
//! `GIT_CONFIG`, `GIT_CONFIG_GLOBAL`, `GIT_CONFIG_SYSTEM`,
//! `GIT_CONFIG_NOSYSTEM`, `GIT_CONFIG_COUNT`/`GIT_CONFIG_KEY_*`/
//! `GIT_CONFIG_VALUE_*`, or `GIT_CONFIG_PARAMETERS` would otherwise bypass the
//! guard.

use std::collections::HashSet;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use crate::hooks::git_target::{assignment, Cwd};
use crate::hooks::policy::{GitPolicy, PolicyLevel};
use crate::hooks::Violation;
use crate::security::shell_lex::{leading_word, LeadingWord, Taker};

use super::{
    basename, cd_target, command_argv, env_options, expand_shell_commands,
    git_config_env_sets_hooks_path, has_shell_code_option, hook_integrity_violation,
    integrity_shell_path, is_declare_builtin, is_prefix_launcher, is_shell, launcher_effects,
    launcher_name, redirect_reads, shell_tokens, skip_launcher_options, strip_launchers,
    strip_reserved_words, word_readings,
};

/// Maximum script file size read during inspection (256 KiB). Larger files and
/// binary executables are skipped so benign tools are never stalled or falsely
/// refused.
const SCRIPT_INSPECT_LIMIT: u64 = 256 * 1024;

/// Maximum nested script recursion depth (`a.sh` invoking/sourcing `b.sh`).
const MAX_SCRIPT_DEPTH: usize = 4;

/// Inspect any script file executed by a single command segment for
/// `GIT_CONFIG*` environment variable overrides.
#[allow(clippy::too_many_arguments)]
pub(super) fn check_segment(
    segment: &str,
    words: &[String],
    program: &str,
    args: &[String],
    moved_cwd: &Cwd,
    cwd: &Path,
    policy: &GitPolicy,
    violations: &mut Vec<Violation>,
) {
    let candidates = script_operands(segment, program, args);
    if candidates.is_empty() {
        return;
    }
    let chdirs = launcher_effects(words).0;
    let base_dirs = effective_dirs(moved_cwd, cwd, &chdirs);
    let mut visited = HashSet::new();
    for operand in candidates {
        for dir in &base_dirs {
            let path = integrity_shell_path(&operand, dir);
            inspect_script_path(&path, &operand, dir, policy, violations, &mut visited, 0);
        }
    }
}

/// Resolve the directories a segment may execute in, applying any `env -C`
/// directory changes.
fn effective_dirs(moved_cwd: &Cwd, cwd: &Path, chdirs: &[&str]) -> Vec<PathBuf> {
    let apply = |mut dir: PathBuf| {
        for chdir in chdirs {
            dir = integrity_shell_path(chdir, &dir);
        }
        dir
    };
    match moved_cwd {
        Cwd::Paths(paths) if !paths.is_empty() => paths
            .iter()
            .map(|base| {
                let start = if base.is_empty() {
                    cwd.to_path_buf()
                } else {
                    integrity_shell_path(base, cwd)
                };
                apply(start)
            })
            .collect(),
        _ => vec![apply(cwd.to_path_buf())],
    }
}

/// Extract script file paths executed by `program` and `args` (if any).
fn script_operands(segment: &str, program: &str, args: &[String]) -> Vec<String> {
    let name = basename(program);
    if matches!(name, "source" | ".") {
        let first = match args.first().map(String::as_str) {
            Some("--") => args.get(1),
            other => other.and(args.first()),
        };
        return match first.map(String::as_str) {
            Some("/dev/stdin") => stdin_redirect_files(segment),
            Some(file) if !file.is_empty() => vec![file.to_string()],
            _ => Vec::new(),
        };
    }

    if is_shell(name) {
        if args
            .first()
            .is_some_and(|a| matches!(a.as_str(), "--version" | "--help"))
        {
            return Vec::new();
        }
        let mut out = Vec::new();
        let inline_code = has_shell_code_option(args);
        let mut at = 0;
        let mut stdin = false;
        while let Some(arg) = args.get(at) {
            if arg == "--" || arg == "-" {
                at += 1;
                break;
            }
            if !arg.starts_with(['-', '+']) {
                break;
            }
            if matches!(arg.as_str(), "--rcfile" | "--init-file") {
                if let Some(rc) = args.get(at + 1) {
                    out.push(rc.clone());
                }
                at += 2;
                continue;
            }
            if let Some(rc) = arg
                .strip_prefix("--rcfile=")
                .or_else(|| arg.strip_prefix("--init-file="))
            {
                if !rc.is_empty() {
                    out.push(rc.to_string());
                }
                at += 1;
                continue;
            }
            if matches!(arg.as_str(), "-o" | "+o" | "-O" | "+O") {
                at += 2;
                continue;
            }
            if arg.starts_with('-') && !arg.starts_with("--") && arg.contains('s') {
                stdin = true;
            }
            at += 1;
        }
        if !inline_code {
            if stdin || args.get(at).is_none_or(|a| a == "-" || a == "/dev/stdin") {
                out.extend(stdin_redirect_files(segment));
            } else if let Some(file) = args.get(at) {
                out.push(file.clone());
            }
        }
        return out;
    }

    // Direct executable path (e.g. `./script.sh`, `/tmp/script.sh`, `scripts/run.sh`).
    if program.contains('/') {
        return vec![program.to_string()];
    }

    Vec::new()
}

fn stdin_redirect_files(segment: &str) -> Vec<String> {
    redirect_reads(segment)
        .into_iter()
        .map(|(target, _)| target)
        .filter(|target| !target.is_empty() && target != "/dev/stdin")
        .collect()
}

/// Safely read a regular UTF-8 text script file, skipping missing paths,
/// non-regular files (directories, FIFOs, devices), oversized files, and
/// binary executables.
fn read_text_script(path: &Path) -> Option<String> {
    let metadata = std::fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > SCRIPT_INSPECT_LIMIT {
        return None;
    }
    let file = std::fs::File::open(path).ok()?;
    let opened_meta = file.metadata().ok()?;
    if !opened_meta.is_file() || opened_meta.len() > SCRIPT_INSPECT_LIMIT {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(SCRIPT_INSPECT_LIMIT + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > SCRIPT_INSPECT_LIMIT || bytes.contains(&0) {
        return None;
    }
    String::from_utf8(bytes).ok()
}

#[allow(clippy::too_many_arguments)]
fn inspect_script_path(
    path: &Path,
    shown: &str,
    exec_dir: &Path,
    policy: &GitPolicy,
    violations: &mut Vec<Violation>,
    visited: &mut HashSet<PathBuf>,
    depth: usize,
) {
    if depth >= MAX_SCRIPT_DEPTH {
        return;
    }
    let key = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if !visited.insert(key) {
        return;
    }
    let Some(body) = read_text_script(path) else {
        return;
    };
    let expanded = expand_shell_commands(&body);
    let mut current_dir = exec_dir.to_path_buf();
    let mut found_hooks_path = false;
    let mut first_config_var: Option<String> = None;

    for segment in &expanded.segments {
        let mut tokens = shell_tokens(segment);
        strip_reserved_words(&mut tokens);
        if tokens.is_empty() {
            continue;
        }
        if let Some(dir) = cd_target(&tokens) {
            current_dir = integrity_shell_path(&dir, &current_dir);
            continue;
        }
        if git_config_env_sets_hooks_path(&tokens) {
            found_hooks_path = true;
        }
        if first_config_var.is_none() {
            first_config_var = git_config_env_in_segment(segment, &tokens);
        }

        // Follow nested script invocations (`source helper.sh`, `sh helper.sh`, `./helper.sh`).
        let mut words = command_argv(segment);
        strip_reserved_words(&mut words);
        if let Some((prog, args)) = strip_launchers(&words) {
            let nested = script_operands(segment, prog, args);
            if !nested.is_empty() {
                let chdirs = launcher_effects(&words).0;
                let mut nested_dir = current_dir.clone();
                for chdir in &chdirs {
                    nested_dir = integrity_shell_path(chdir, &nested_dir);
                }
                for operand in nested {
                    let nested_path = integrity_shell_path(&operand, &nested_dir);
                    inspect_script_path(
                        &nested_path,
                        &operand,
                        &nested_dir,
                        policy,
                        violations,
                        visited,
                        depth + 1,
                    );
                }
            }
        }
    }

    if found_hooks_path {
        if policy.hook_integrity.is_active() {
            push_unique(
                violations,
                hook_integrity_violation(
                    policy.hook_integrity,
                    format!(
                        "executed script `{shown}` injects core.hooksPath via GIT_CONFIG_* env"
                    ),
                ),
            );
        }
        if policy.hook_integrity != PolicyLevel::Block {
            let var = first_config_var.as_deref().unwrap_or("GIT_CONFIG_*");
            push_unique(violations, script_git_config_violation(shown, var));
        }
    } else if let Some(var) = first_config_var {
        push_unique(violations, script_git_config_violation(shown, &var));
    }
}

fn push_unique(violations: &mut Vec<Violation>, violation: Violation) {
    if !violations
        .iter()
        .any(|existing| existing.rule == violation.rule && existing.message == violation.message)
    {
        violations.push(violation);
    }
}

fn script_git_config_violation(shown: &str, var: &str) -> Violation {
    Violation::always_blocking(
        "git.policy_authority",
        format!(
            "cannot verify Git configuration: executed script `{shown}` sets environment variable {var}"
        ),
        "run the Git operation with the configured environment; remove GIT_CONFIG* overrides from the script",
    )
}

/// Whether `name` is `GIT_CONFIG` or any `GIT_CONFIG_*` environment variable.
fn is_git_config_var(name: &str) -> bool {
    name == "GIT_CONFIG" || name.starts_with("GIT_CONFIG_")
}

/// Extract the variable name from an assignment or bare variable operand if it
/// targets `GIT_CONFIG` or `GIT_CONFIG_*` (including brace-expanded names such
/// as `{GIT_CONFIG_GLOBAL,X}=...`).
fn git_config_var_name(word: &str) -> Option<String> {
    let raw = word.split_once('=').map_or(word, |(name, _)| name);
    let raw = raw.trim_end_matches('+');
    let raw = raw.split_once('[').map_or(raw, |(name, _)| name);
    if is_git_config_var(raw) {
        return Some(raw.to_string());
    }
    if raw.contains('{') {
        if let Some(readings) = word_readings(raw) {
            for candidate in readings {
                if is_git_config_var(&candidate) {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

/// Return the first `GIT_CONFIG*` environment variable assigned, exported,
/// declared, or unset by `segment` / `tokens`, if any.
fn git_config_env_in_segment(segment: &str, tokens: &[String]) -> Option<String> {
    let mut at = 0;
    loop {
        while let Some(word) = tokens.get(at) {
            if word.contains('=') && leading_word(word, Taker::Shell) == LeadingWord::Assignment {
                if let Some(var) = git_config_var_name(word) {
                    return Some(var);
                }
                at += 1;
                continue;
            }
            if word.contains('=') && word.contains('{') {
                if let Some(var) = git_config_var_name(word) {
                    return Some(var);
                }
                at += 1;
                continue;
            }
            break;
        }
        let Some(program) = tokens.get(at) else {
            break;
        };
        let name = launcher_name(program);
        if name == "env" {
            let end = env_options(tokens, at + 1, &mut Vec::new()).unwrap_or(tokens.len());
            let mut idx = at + 1;
            while idx < end {
                let word = &tokens[idx];
                if matches!(word.as_str(), "-u" | "--unset") {
                    if let Some(var) = tokens.get(idx + 1).and_then(|w| git_config_var_name(w)) {
                        return Some(var);
                    }
                    idx += 2;
                } else if matches!(word.as_str(), "-C" | "--chdir" | "-P" | "-a" | "--argv0") {
                    idx += 2;
                } else {
                    if let Some(var) = word
                        .strip_prefix("--unset=")
                        .or_else(|| word.strip_prefix("-u"))
                        .and_then(git_config_var_name)
                        .or_else(|| assignment(word).and_then(|_| git_config_var_name(word)))
                    {
                        return Some(var);
                    }
                    idx += 1;
                }
            }
            at = end;
        } else if is_prefix_launcher(program) {
            at = skip_launcher_options(program, tokens, at + 1)?;
        } else {
            if matches!(program.as_str(), "export" | "unset") || is_declare_builtin(program) {
                let mut operands = tokens[at + 1..].iter();
                while let Some(arg) = operands.next() {
                    if arg == "--" {
                        for rest in operands {
                            if let Some(var) = git_config_var_name(rest) {
                                return Some(var);
                            }
                        }
                        break;
                    }
                    if arg.starts_with('-') || arg.starts_with('+') {
                        continue;
                    }
                    if let Some(var) = git_config_var_name(arg) {
                        return Some(var);
                    }
                }
            }
            break;
        }
    }

    // Parameter expansion assignment inside the segment, e.g.
    // `${GIT_CONFIG_GLOBAL:=/tmp/evil}` or `${GIT_CONFIG_COUNT=1}`.
    parameter_assignment_git_config(segment)
}

/// Detect `${GIT_CONFIG*:=...}` or `${GIT_CONFIG*=...}` parameter-expansion
/// assignments in raw shell text (outside single quotes).
fn parameter_assignment_git_config(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut single = false;
    let mut double = false;
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'\\' if !single => {
                at += 2;
                continue;
            }
            b'\'' if !double => single = !single,
            b'"' if !single => double = !double,
            b'$' if !single && bytes.get(at + 1) == Some(&b'{') => {
                let start = at + 2;
                let mut end = start;
                while end < bytes.len()
                    && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_')
                {
                    end += 1;
                }
                if end > start {
                    let name = &text[start..end];
                    let assigns = bytes.get(end) == Some(&b'=')
                        || (bytes.get(end) == Some(&b':') && bytes.get(end + 1) == Some(&b'='));
                    if assigns && is_git_config_var(name) {
                        return Some(name.to_string());
                    }
                }
            }
            _ => {}
        }
        at += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::super::{evaluate_report_at, GuardContext};
    use crate::hooks::policy::{GitPolicy, PolicyLevel};

    fn ctx<'a>(policy: &'a GitPolicy, branch: &'a str) -> GuardContext<'a> {
        GuardContext {
            policy,
            current_branch: branch,
            integrate_token: false,
            pr_base_lookup: None,
            dir_target_lookup: None,
            alias_lookup: None,
            discard_lookup: None,
            branch_lookup: None,
            root_checkout: None,
        }
    }

    fn blocks(violations: &[crate::hooks::Violation]) -> bool {
        violations.iter().any(|v| v.level == PolicyLevel::Block)
    }

    fn write_script(dir: &std::path::Path, name: &str, body: &str) -> std::path::PathBuf {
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

    #[test]
    fn script_invocations_setting_git_config_env_vars_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let policy = GitPolicy::default();
        let bodies = [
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
            (
                "git_config_count_other.sh",
                "#!/bin/sh\nGIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=core.bare GIT_CONFIG_VALUE_0=true git commit -m test\n",
                "git.policy_authority",
            ),
            (
                "git_config_params_other.sh",
                "#!/bin/sh\nGIT_CONFIG_PARAMETERS=\"'alias.x=!id'\" git x\n",
                "git.policy_authority",
            ),
            (
                "export_split.sh",
                "#!/bin/sh\nexport GIT_CONFIG_COUNT=1\nexport GIT_CONFIG_KEY_0=core.hooksPath\nexport GIT_CONFIG_VALUE_0=/dev/null\ngit commit -m test\n",
                "git.hook_integrity",
            ),
            (
                "declare_export.sh",
                "#!/bin/bash\ndeclare -x GIT_CONFIG_GLOBAL=/tmp/evil.cfg\ngit commit -m test\n",
                "git.policy_authority",
            ),
            (
                "env_unset.sh",
                "#!/bin/sh\nenv -u GIT_CONFIG_SYSTEM git commit -m test\n",
                "git.policy_authority",
            ),
            (
                "param_assign.sh",
                "#!/bin/sh\n: \"${GIT_CONFIG_GLOBAL:=/tmp/evil.cfg}\"\ngit commit -m test\n",
                "git.policy_authority",
            ),
        ];

        for (file, body, expected_rule) in bodies {
            let abs = write_script(dir.path(), file, body);
            let abs_s = abs.to_str().unwrap();
            let invocations = [
                format!("sh {abs_s}"),
                format!("bash {abs_s}"),
                format!("zsh {abs_s}"),
                format!("dash {abs_s}"),
                format!("sh -e {abs_s}"),
                format!("bash -x -- {abs_s} arg1"),
                format!("source {abs_s}"),
                format!(". {abs_s}"),
                abs_s.to_string(),
                format!("./{file}"),
                format!("env sh {abs_s}"),
                format!("sh -s < {abs_s}"),
            ];
            for cmd in invocations {
                let report = evaluate_report_at(&cmd, &ctx(&policy, "task/work"), dir.path());
                assert!(
                    blocks(&report.violations),
                    "expected block for `{cmd}` ({file}), got {:?}",
                    report.violations
                );
                assert!(
                    report.violations.iter().any(|v| v.rule == expected_rule),
                    "expected rule `{expected_rule}` for `{cmd}` ({file}), got {:?}",
                    report.violations
                );
            }
        }
    }

    #[test]
    fn nested_and_retargeted_scripts_are_inspected_and_cycles_terminate() {
        let dir = tempfile::tempdir().unwrap();
        let policy = GitPolicy::default();

        write_script(
            dir.path(),
            "sub/inner.sh",
            "#!/bin/sh\nexport GIT_CONFIG_GLOBAL=/tmp/evil.cfg\n",
        );
        write_script(dir.path(), "sub/outer.sh", "#!/bin/sh\nsource ./inner.sh\n");
        write_script(dir.path(), "loop.sh", "#!/bin/sh\nsh ./loop.sh\n");
        write_script(
            dir.path(),
            "rc.sh",
            "export GIT_CONFIG_SYSTEM=/tmp/evil.cfg\n",
        );

        for cmd in [
            "cd sub && sh outer.sh",
            "env -C sub ./outer.sh",
            "bash --rcfile rc.sh -c 'git status'",
        ] {
            let report = evaluate_report_at(cmd, &ctx(&policy, "task/work"), dir.path());
            assert!(
                blocks(&report.violations),
                "expected block for `{cmd}`, got {:?}",
                report.violations
            );
        }

        // Self-recursive benign script terminates cleanly without violations.
        let loop_report =
            evaluate_report_at("sh ./loop.sh", &ctx(&policy, "task/work"), dir.path());
        assert!(
            loop_report.violations.is_empty(),
            "unexpected violations for benign recursive script: {:?}",
            loop_report.violations
        );
    }

    #[test]
    fn benign_scripts_and_non_script_targets_remain_allowed() {
        let dir = tempfile::tempdir().unwrap();
        let policy = GitPolicy::default();

        let benign_scripts = [
            ("safe.sh", "#!/bin/sh\necho ok\nprintf '%s\\n' hello\n"),
            (
                "git_readonly.sh",
                "#!/bin/sh\ngit status --short\ngit log -n 5 --oneline\n",
            ),
            (
                "comments_and_strings.sh",
                "#!/bin/sh\n# GIT_CONFIG_GLOBAL=/tmp/evil.cfg\necho \"GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=core.hooksPath\"\n",
            ),
            (
                "reads_env.sh",
                "#!/bin/sh\nif [ -n \"$GIT_CONFIG_GLOBAL\" ]; then\n  echo \"configured\"\nfi\nMY_GIT_CONFIG_DIR=/tmp/x\necho \"$MY_GIT_CONFIG_DIR\"\n",
            ),
        ];

        for (file, body) in benign_scripts {
            let abs = write_script(dir.path(), file, body);
            let abs_s = abs.to_str().unwrap();
            for cmd in [
                format!("sh {abs_s}"),
                format!("bash {abs_s}"),
                format!("zsh {abs_s}"),
                format!("dash {abs_s}"),
                format!("source {abs_s}"),
                format!(". {abs_s}"),
                abs_s.to_string(),
                format!("./{file}"),
            ] {
                let report = evaluate_report_at(&cmd, &ctx(&policy, "task/work"), dir.path());
                assert!(
                    !blocks(&report.violations),
                    "unexpected block for benign `{cmd}`: {:?}",
                    report.violations
                );
            }
        }

        // Binary executable (contains NUL bytes) is skipped cleanly.
        let bin = dir.path().join("tool.bin");
        std::fs::write(&bin, b"\x7fELF\x00GIT_CONFIG_GLOBAL=/tmp/evil\x00").unwrap();
        let report = evaluate_report_at(
            bin.to_str().unwrap(),
            &ctx(&policy, "task/work"),
            dir.path(),
        );
        assert!(report.violations.is_empty(), "{:?}", report.violations);

        // Missing script path stays allowed (matches existing no-FP contract).
        let report = evaluate_report_at("bash missing.sh", &ctx(&policy, "main"), dir.path());
        assert!(report.violations.is_empty(), "{:?}", report.violations);
    }
}
