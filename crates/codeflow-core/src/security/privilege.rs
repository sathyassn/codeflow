//! Detects privilege escalation attempts.
//!
//! Checks for: Unix and Windows privilege launchers, run directly, chained,
//! piped to, or wrapped in a quoted shell `-c` string or an `eval`; and
//! environment manipulation (`LD_PRELOAD`, a `PATH` through `/tmp`).
//!
//! A shell `-c` string or `eval` that reaches no launcher, a leading
//! `source` or `.`, and `LD_LIBRARY_PATH` are ordinary work and are not
//! reported here: `security.privilege_escalation` blocks by default
//! (ADR-0075 D5). The separate `security.script_bypass` key is unsupported
//! and has no effect.

use std::sync::OnceLock;

use regex::Regex;

use super::{block, CheckContext, SecurityModule, Verdict};

/// Commands that escalate privileges.
const PRIV_ESC_CMDS: &[&str] = &["sudo", "sudoedit", "su", "doas", "pkexec", "runuser"];

/// Trailing token boundary after a chained privilege command: end-of-string,
/// any character that cannot continue an identifier or path segment, or a
/// shell/zsh glob or qualifier metacharacter (`#`, `(`, `*`, `?`, `[`) later
/// in the same token. Plain prefixed words such as `suite-inputs.tsv` or
/// `summary` are allowed, while shell operators, redirections, `$IFS`, quotes,
/// backslash escapes, and zsh extendedglob/qualifier bypasses (`sudoa#`,
/// `sudoa(#c0,1)`, `supersedes(e:...)`) still block.
const PRIV_CMD_BOUNDARY: &str = r"(?:$|[^A-Za-z0-9_.\-/]|[A-Za-z0-9_.\-/]*[#(*?\[])";

fn windows_priv_esc_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)(?:^|[;&|]\s*)(?:\S*[\\/])?(?:gsudo|runas(?:\.exe)?)(?:\s|$)")
            .expect("valid")
    })
}

fn elevated_start_process_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\bStart-Process\b[^\r\n]*\s-Verb\s+RunAs\b").expect("valid"))
}

fn bash_c_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"bash\s+-[a-z]*c\s+["']"#).expect("valid"))
}

fn sh_c_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    // Anchor to start-of-string or whitespace so the "sh" tail of "zsh -c"
    // is not misclassified as "sh -c" (which would shadow zsh_c_re below).
    RE.get_or_init(|| Regex::new(r#"(?:^|\s)sh\s+-[a-z]*c\s+["']"#).expect("valid"))
}

fn zsh_c_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"zsh\s+-[a-z]*c\s+["']"#).expect("valid"))
}

fn eval_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?:^|[\s;&|(])eval\s").expect("valid"))
}

/// A privilege launcher as a whole word, optionally path-qualified, inside
/// a wrapped command string: `sudo` in `bash -c "sudo id"`, but not in
/// `sudoku` or `pseudo`.
fn launcher_word_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"(?i)(?:^|[\s;&|("'`])(?:[^\s;&|("'`]*[\\/])?(sudo|sudoedit|su|doas|pkexec|runuser|gsudo|runas)(?:\.exe)?(?:$|[\s;&|)"'`])"#,
        )
        .expect("valid")
    })
}

fn path_tmp_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"PATH=.*:/tmp").expect("valid"))
}

fn ld_preload_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"LD_PRELOAD=").expect("valid"))
}

/// Build chained (`&&` / `||`) privilege patterns lazily.
fn priv_and_or_patterns() -> &'static Vec<Regex> {
    static PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        PRIV_ESC_CMDS
            .iter()
            .map(|priv_cmd| {
                Regex::new(&format!(
                    r"(?:&&|\|\|)\s*{}{}",
                    regex::escape(priv_cmd),
                    PRIV_CMD_BOUNDARY
                ))
                .expect("valid")
            })
            .collect()
    })
}

/// Build semicolon-chained (`;`) privilege patterns lazily.
fn priv_semicolon_patterns() -> &'static Vec<Regex> {
    static PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        PRIV_ESC_CMDS
            .iter()
            .map(|priv_cmd| {
                Regex::new(&format!(
                    r";\s*{}{}",
                    regex::escape(priv_cmd),
                    PRIV_CMD_BOUNDARY
                ))
                .expect("valid")
            })
            .collect()
    })
}

/// Build pipe-to-privilege patterns lazily.
fn priv_pipe_patterns() -> &'static Vec<Regex> {
    static PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        PRIV_ESC_CMDS
            .iter()
            .map(|priv_cmd| {
                Regex::new(&format!(
                    r"\|\s*{}{}",
                    regex::escape(priv_cmd),
                    PRIV_CMD_BOUNDARY
                ))
                .expect("valid")
            })
            .collect()
    })
}

pub struct PrivilegeModule;

impl SecurityModule for PrivilegeModule {
    fn name(&self) -> &'static str {
        "privilege-protection"
    }

    fn check(&self, ctx: &CheckContext<'_>) -> Option<Verdict> {
        let cmd = ctx.command;

        if let Some(v) = check_priv_chaining(cmd) {
            return Some(v);
        }

        if let Some(v) = check_direct_priv_esc(cmd) {
            return Some(v);
        }

        if let Some(v) = check_wrapped_launcher(cmd) {
            return Some(v);
        }

        if let Some(v) = check_env_manipulation(cmd) {
            return Some(v);
        }

        None
    }
}

fn check_priv_chaining(cmd: &str) -> Option<Verdict> {
    let and_or_patterns = priv_and_or_patterns();
    let semicolon_patterns = priv_semicolon_patterns();
    let pipe_patterns = priv_pipe_patterns();

    for (i, priv_cmd) in PRIV_ESC_CMDS.iter().enumerate() {
        // && or || chaining.
        if and_or_patterns[i].is_match(cmd) {
            return Some(block(
                "Privilege Escalation",
                &format!("Chained {priv_cmd} command"),
                &format!("&& {priv_cmd} / || {priv_cmd}"),
            ));
        }
        // Semicolon chaining.
        if semicolon_patterns[i].is_match(cmd) {
            return Some(block(
                "Privilege Escalation",
                &format!("Semicolon chained {priv_cmd}"),
                &format!("; {priv_cmd}"),
            ));
        }
        // Pipe to privilege command.
        if pipe_patterns[i].is_match(cmd) {
            return Some(block(
                "Privilege Escalation",
                &format!("Piped to {priv_cmd} command"),
                &format!("| {priv_cmd}"),
            ));
        }
    }
    None
}

fn check_direct_priv_esc(cmd: &str) -> Option<Verdict> {
    for priv_cmd in PRIV_ESC_CMDS {
        if cmd.starts_with(&format!("{priv_cmd} ")) || cmd == *priv_cmd {
            return Some(block(
                "Privilege Escalation",
                &format!("{priv_cmd} command not permitted"),
                priv_cmd,
            ));
        }
    }
    if windows_priv_esc_re().is_match(cmd) {
        return Some(block(
            "Privilege Escalation",
            "Windows privilege launcher not permitted",
            "gsudo/runas",
        ));
    }
    if elevated_start_process_re().is_match(cmd) {
        return Some(block(
            "Privilege Escalation",
            "Elevated PowerShell process launch not permitted",
            "Start-Process -Verb RunAs",
        ));
    }
    None
}

/// A launcher reached through a quoted shell `-c` string or an `eval`.
fn check_wrapped_launcher(cmd: &str) -> Option<Verdict> {
    let wrapper = [
        (bash_c_re(), "bash -c"),
        (sh_c_re(), "sh -c"),
        (zsh_c_re(), "zsh -c"),
        (eval_re(), "eval"),
    ]
    .into_iter()
    .find(|(re, _)| re.is_match(cmd))
    .map(|(_, name)| name)?;
    let launcher = launcher_word_re().captures(cmd)?.get(1)?.as_str();
    Some(block(
        "Privilege Escalation",
        &format!("{launcher} wrapped in {wrapper}"),
        wrapper,
    ))
}

fn check_env_manipulation(cmd: &str) -> Option<Verdict> {
    if path_tmp_re().is_match(cmd) {
        return Some(block(
            "Environment Manipulation",
            "PATH modification with /tmp",
            "PATH=/tmp",
        ));
    }
    if ld_preload_re().is_match(cmd) {
        return Some(block(
            "Environment Manipulation",
            "LD_PRELOAD injection attempt",
            "LD_PRELOAD",
        ));
    }
    None
}

#[cfg(test)]
mod tests {
    use std::sync::OnceLock;

    use super::*;
    use crate::security::SecurityPolicy;

    fn test_policy() -> &'static SecurityPolicy {
        static POLICY: OnceLock<SecurityPolicy> = OnceLock::new();
        POLICY.get_or_init(SecurityPolicy::defaults)
    }

    fn ctx(cmd: &str) -> CheckContext<'_> {
        CheckContext {
            command: cmd,
            sandbox_bypass: false,
            current_branch: "feat/test",
            policy: test_policy(),
        }
    }

    #[test]
    fn test_safe_command() {
        assert!(PrivilegeModule.check(&ctx("ls -la")).is_none());
    }

    #[test]
    fn test_sudo_direct() {
        let v = PrivilegeModule.check(&ctx("sudo apt-get install")).unwrap();
        assert!(!v.allow);
        assert_eq!(v.category, "Privilege Escalation");
    }

    #[test]
    fn test_su_direct() {
        assert!(PrivilegeModule.check(&ctx("su root")).is_some());
    }

    #[test]
    fn test_doas_direct() {
        assert!(PrivilegeModule
            .check(&ctx("doas cat /etc/shadow"))
            .is_some());
    }

    #[test]
    fn test_windows_privilege_launchers() {
        for cmd in [
            "gsudo winget upgrade",
            "runas /user:Administrator cmd",
            "echo ok && gsudo Remove-Item file",
            "Start-Process powershell -Verb RunAs",
        ] {
            assert!(
                PrivilegeModule.check(&ctx(cmd)).is_some(),
                "should identify privilege escalation: {cmd}"
            );
        }
    }

    #[test]
    fn test_chained_sudo() {
        assert!(PrivilegeModule
            .check(&ctx("echo test && sudo rm file"))
            .is_some());
    }

    #[test]
    fn test_or_chained_sudo() {
        // The `|| {priv}` OR-chaining branch (distinct from `&&`).
        assert!(PrivilegeModule.check(&ctx("false || sudo rm f")).is_some());
    }

    #[test]
    fn test_semicolon_sudo() {
        assert!(PrivilegeModule
            .check(&ctx("echo test; sudo rm file"))
            .is_some());
    }

    #[test]
    fn test_piped_sudo() {
        assert!(PrivilegeModule
            .check(&ctx("echo test | sudo tee file"))
            .is_some());
    }

    #[test]
    fn test_bash_c_reaching_a_launcher() {
        let v = PrivilegeModule.check(&ctx("bash -c 'sudo id'")).unwrap();
        assert_eq!(v.category, "Privilege Escalation");
        assert_eq!(v.reason, "sudo wrapped in bash -c");
        assert!(PrivilegeModule
            .check(&ctx("bash -c \"echo x && /usr/bin/doas true\""))
            .is_some());
        assert!(PrivilegeModule.check(&ctx("bash -lc 'sudo id'")).is_some());
    }

    #[test]
    fn test_sh_c() {
        let v = PrivilegeModule.check(&ctx("sh -c 'su -'")).unwrap();
        assert!(!v.allow);
        assert_eq!(v.category, "Privilege Escalation");
        assert_eq!(v.reason, "su wrapped in sh -c");
        assert_eq!(v.pattern, "sh -c");
    }

    #[test]
    fn test_zsh_c() {
        // Regression: the "sh" tail of "zsh -c" must not be mislabeled as
        // "sh -c" — zsh_c_re owns this input and reports the zsh label.
        let v = PrivilegeModule.check(&ctx("zsh -c 'pkexec x'")).unwrap();
        assert!(!v.allow);
        assert_eq!(v.reason, "pkexec wrapped in zsh -c");
        assert_eq!(v.pattern, "zsh -c");
    }

    #[test]
    fn test_eval_reaching_a_launcher() {
        assert!(PrivilegeModule.check(&ctx("eval sudo rm -rf /")).is_some());
    }

    /// D5 blocks escalation, including wrapped forms; a wrapper that reaches
    /// no launcher, `source`, `.` and `LD_LIBRARY_PATH` are ordinary work.
    #[test]
    fn test_ordinary_wrappers_and_library_paths_are_not_escalation() {
        for cmd in [
            "bash -c 'printf ok'",
            "bash -lc 'cargo test --workspace'",
            "sh -c 'echo sudoku'",
            "zsh -c 'echo pseudo'",
            "eval \"$(direnv export bash)\"",
            "eval rm -rf build",
            "source .venv/bin/activate",
            ". ./env.sh",
            "LD_LIBRARY_PATH=/opt/lib cargo test",
            "sudoku --help",
            "grep -rn sudo docs/",
        ] {
            assert!(PrivilegeModule.check(&ctx(cmd)).is_none(), "{cmd}");
        }
    }

    #[test]
    fn test_ld_preload() {
        assert!(PrivilegeModule
            .check(&ctx("LD_PRELOAD=/tmp/evil.so ls"))
            .is_some());
    }

    #[test]
    fn test_path_tmp() {
        assert!(PrivilegeModule.check(&ctx("PATH=/usr/bin:/tmp")).is_some());
    }

    #[test]
    fn test_semicolon_word_boundary_allows_prefixed_tokens() {
        for cmd in [
            "echo \"header; suite-inputs.tsv\"",
            "printf '%s\\n' '; suite-inputs.tsv'",
            "echo ok; suite-inputs.tsv",
            "echo ok; sudoku --help",
            "echo ok; sudoers-check",
            "echo ok; doas-notes.md",
            "echo ok; pkexec-policy.xml",
            "echo ok; runuser-guide.md",
            "echo ok && suite-inputs.tsv",
            "echo ok || suite-inputs.tsv",
            "echo ok | suite-inputs.tsv",
        ] {
            assert!(
                PrivilegeModule.check(&ctx(cmd)).is_none(),
                "false positive on prefixed token: {cmd}"
            );
        }
    }

    #[test]
    fn test_chained_su_and_siblings_still_block() {
        for cmd in [
            "su",
            "su -",
            "su root",
            "su admin-01",
            "echo ok; su",
            "echo ok; su -",
            "echo ok; su root",
            "echo ok; su admin-01",
            "echo ok;su -",
            "echo ok; su; id",
            "echo ok && su",
            "echo ok && su -",
            "echo ok && su root",
            "echo ok && su admin-01",
            "false || su root",
            "echo ok | su -",
            "echo ok; sudo id",
            "echo ok; sudoedit /etc/passwd",
            "sudoedit /etc/passwd",
            "echo ok; doas id",
            "echo ok; pkexec id",
            "echo ok; runuser -u root id",
            "echo ok; su>/dev/null",
            "echo ok; su<file",
            "echo ok; su${IFS}root",
            "echo ok; su$IFS-",
            "echo ok; su\"\" root",
            "echo ok; su\\ root",
            "echo ok; su'' -",
        ] {
            assert!(
                PrivilegeModule.check(&ctx(cmd)).is_some(),
                "real privilege escalation must still block: {cmd}"
            );
        }
    }

    #[test]
    fn test_unquoted_pipe_and_quote_bypass_attacks_still_block() {
        for cmd in [
            "echo ok | su",
            "echo ok | su -",
            "echo ok | su root",
            "echo ok |su -",
            "echo ok | sudo tee file",
            "echo ok | doas sh",
            "echo ok | pkexec id",
            "echo ok | runuser -u root id",
            "echo ok | gsudo id",
            "echo ok | su${IFS}-",
            "echo ok | su\"\" -",
            "echo ok | su\\ -",
            // Earlier quoted alternation must never mask a later unquoted pipe.
            "git grep -E 'foo|suite.*' | su -",
            "echo 'foo|su' | su -",
            "echo \"foo|suite.*\" | sudo id",
            // Escaped quotes and backslashes must preserve real quote boundaries.
            "echo \"\\\"\" | su -",
            "echo \"\\\\\" | su -",
            "echo \\' | su -",
            "echo \\\" | su -",
            // Unbalanced quotes fail closed.
            "echo 'unclosed | su -",
            "echo \"unclosed | su -",
            // Command / parameter substitution inside quotes fails closed.
            "echo \"$(echo ok | su -)\"",
            "echo \"`echo ok | su -`\"",
            "echo \"${ echo ok | su -; }\"",
            "printf '%n' 'a[$(true | su -)]'",
            // ANSI-C quotes fail closed and track escaped quotes accurately.
            "echo $'foo\\' | su -'",
            "echo $'foo\\'' | su -",
            // Shell comments and heredocs with apostrophes must not hide pipes.
            "echo hi # '\necho ok | su -\necho bye # '",
            "cat <<EOF\ndon't\nEOF\necho ok | su -\ncat <<EOF\nwon't\nEOF",
            // Multiline quoted pipe fails closed.
            "echo 'a\n| su -'",
            // Wrapped shells and eval still block.
            "bash -c 'echo ok | su -'",
            "sh -c 'echo ok | su -'",
            "/bin/sh -c 'echo ok | su -'",
            "zsh -c 'echo ok | su -'",
            "eval 'echo ok | su -'",
        ] {
            assert!(
                PrivilegeModule.check(&ctx(cmd)).is_some(),
                "unquoted pipe or quote-bypass attack must still block: {cmd}"
            );
        }
    }
}
