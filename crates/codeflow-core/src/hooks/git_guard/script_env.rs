//! Inspect executed script files for per-process `GIT_CONFIG*` environment
//! variable overrides (`TSK-1705`).
//!
//! Direct command-line `GIT_CONFIG*` overrides are caught on the outer command
//! line, but executing a script file (`sh /path/to/script.sh`, `bash ...`,
//! `zsh ...`, `dash ...`, `source`/`.`, `python`/`python3`/`perl`/`ruby`/`node`,
//! or a direct executable path) that sets `GIT_CONFIG`, `GIT_CONFIG_GLOBAL`,
//! `GIT_CONFIG_SYSTEM`, `GIT_CONFIG_COUNT`/`GIT_CONFIG_KEY_*`/
//! `GIT_CONFIG_VALUE_*`, or `GIT_CONFIG_PARAMETERS` would otherwise bypass the
//! guard.
//!
//! A script whose exact bytes are the blob the session repository's policy
//! authority commit records at the same path, and which the index tracks
//! with that blob, is landed repository code: its own `GIT_CONFIG*`
//! findings under `git.policy_authority` are not raised (item 2190). See
//! [`LandedTrust`] for the conditions.
//!
//! Three further false-positive classes are handled explicitly (item 2457):
//! - Plain read-only shell syntax checks (`bash -n <file>`, `sh -n <file>`,
//!   `-o noexec`, without execution or interactive flags) do not execute the
//!   script and are not inspected under `git.policy_authority`.
//! - Non-shell scripts are tokenized so mere string-literal, comment,
//!   denylist, read, or delete mentions of `GIT_CONFIG*` are distinguished
//!   from actual environment variable writes/exports or shell execution sinks.
//! - Genuine test files acting on an isolated temporary repository may set
//!   `GIT_CONFIG_GLOBAL` (alongside `GIT_CONFIG_NOSYSTEM`) ONLY when every
//!   override value points to null (`os.devnull`, `/dev/null`, `NUL`, empty)
//!   or a path derived directly from a test-created temporary directory with
//!   no parent traversal.

mod analysis;

pub(crate) use analysis::joined::joined_texts;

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

/// Maximum script file size inspected (1 MiB, raised from 256 KiB for test
/// scripts of up to about 900 KB). Non-binary text scripts larger than this
/// cap have their prefix scanned first and fail closed if no violation is
/// found in the prefix.
const SCRIPT_INSPECT_LIMIT: usize = 1024 * 1024;

/// Maximum nested script recursion depth (`a.sh` invoking/sourcing `b.sh`).
/// Unvisited non-binary scripts beyond this depth fail closed.
const MAX_SCRIPT_DEPTH: usize = 4;

/// How a script operand should be analyzed once read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScriptKind {
    /// Shell script (`sh`, `bash`, `zsh`, `dash`, `source`, `.`).
    Shell,
    /// Non-shell interpreter script (`python`, `python3`, `perl`, `ruby`, `node`).
    NonShell,
    /// Direct executable path (`./script`): decide from shebang (default shell).
    Auto,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ScriptOperand {
    path: String,
    kind: ScriptKind,
}

/// Outcome of bounded non-blocking script reading.
enum ScriptRead {
    /// Missing, unreadable, non-regular file (directory, FIFO, device), or
    /// compiled binary executable.
    Skip,
    /// Regular text script within [`SCRIPT_INSPECT_LIMIT`], with the Git blob
    /// id of its exact bytes as read (before NUL stripping), or `None` when
    /// the id could not be computed.
    Text(String, Option<git2::Oid>),
    /// Regular text script exceeding [`SCRIPT_INSPECT_LIMIT`]: holds the
    /// decoded prefix up to the cap so prefix violations report their specific
    /// reason before failing closed on size.
    OversizedPrefix(String),
}

/// Inspect any script file executed by a single command segment for
/// `GIT_CONFIG*` environment variable overrides.
#[allow(clippy::too_many_arguments)]
pub(super) fn check_segment(
    segment: &str,
    words: &[String],
    program: &str,
    args: &[String],
    moved_cwd: impl FnOnce() -> Cwd,
    cwd: &Path,
    policy: &GitPolicy,
    violations: &mut Vec<Violation>,
) {
    check_segment_with_options(
        segment, words, program, args, moved_cwd, cwd, policy, violations, false,
    );
}

/// Inspect any script file executed by a single command segment for
/// `GIT_CONFIG*` environment variable overrides.
///
/// When `skip_non_executable_data_file` is `true` (used strictly for
/// speculative `unread_starts` candidates in `grep`/`egrep`/`fgrep`/`rg`
/// data-file operand positions on a single clean segment with no write
/// redirections or substitutions; `TSK-1751`), a direct-path
/// (`ScriptKind::Auto`) operand that opens as a plain non-executable regular
/// file with no `#!` shebang is skipped rather than misclassified as an
/// executed script. Explicit shells, interpreters, `source`/`.`, executable
/// files, and `#!` scripts remain inspected fail-closed.
#[allow(clippy::too_many_arguments)]
pub(super) fn check_segment_with_options(
    segment: &str,
    words: &[String],
    program: &str,
    args: &[String],
    moved_cwd: impl FnOnce() -> Cwd,
    cwd: &Path,
    policy: &GitPolicy,
    violations: &mut Vec<Violation>,
    skip_non_executable_data_file: bool,
) {
    let candidates = script_operands(segment, words, program, args);
    if candidates.is_empty() {
        return;
    }
    let moved_cwd = moved_cwd();
    let chdirs = launcher_effects(words).0;
    let base_dirs = effective_dirs(&moved_cwd, cwd, &chdirs);
    let mut visited = HashSet::new();
    let trust = LandedTrust::new(cwd);
    for operand in candidates {
        for dir in &base_dirs {
            let path = integrity_shell_path(&operand.path, dir);
            inspect_script_path(
                &path,
                &operand.path,
                operand.kind,
                dir,
                policy,
                violations,
                &mut visited,
                &trust,
                0,
                skip_non_executable_data_file,
            );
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

/// Whether `name` is a supported non-shell script interpreter.
fn is_non_shell_interpreter(name: &str) -> bool {
    matches!(
        name,
        "python" | "python3" | "perl" | "ruby" | "node" | "nodejs"
    ) || name
        .strip_prefix("python3.")
        .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
}

/// Whether `program` names a direct executable script path (containing `/` on
/// all platforms, or `\` on Windows for quoted paths such as `'C:\path\run.sh'`).
fn is_direct_script_path(program: &str, windows: bool) -> bool {
    program.contains('/') || (windows && program.contains('\\'))
}

/// Extract script file paths executed by `program` and `args` (if any).
fn script_operands(
    segment: &str,
    words: &[String],
    program: &str,
    args: &[String],
) -> Vec<ScriptOperand> {
    let name = basename(program);
    if matches!(name, "source" | ".") {
        let first = match args.first().map(String::as_str) {
            Some("--") => args.get(1),
            _ => args.first(),
        };
        return match first.map(String::as_str) {
            Some("/dev/stdin") => stdin_redirect_operands(segment, ScriptKind::Shell),
            Some(file) if !file.is_empty() => vec![ScriptOperand {
                path: file.to_string(),
                kind: ScriptKind::Shell,
            }],
            _ => Vec::new(),
        };
    }

    if is_shell(name) {
        return shell_script_operands(segment, name, words, args);
    }

    if is_non_shell_interpreter(name) {
        return non_shell_script_operands(segment, name, args);
    }

    // Direct executable path (e.g. `./script.sh`, `/tmp/script.py`, `scripts/run`,
    // or a quoted Windows path such as `'C:\path\script.sh'`).
    if is_direct_script_path(program, cfg!(windows)) {
        return vec![ScriptOperand {
            path: program.to_string(),
            kind: ScriptKind::Auto,
        }];
    }

    Vec::new()
}

/// Whether `name` is a POSIX/Bourne shell where `-n` / `-o noexec` performs a
/// read-only syntax check without executing commands. Explicitly excludes
/// `PowerShell` (`pwsh`/`powershell`, where `-n` is not noexec) and shells with
/// different option grammars.
fn is_posix_noexec_shell(name: &str) -> bool {
    let name = name.strip_suffix(".exe").unwrap_or(name);
    let bytes = name.as_bytes();
    let mut end = bytes.len();
    while end > 0 && (bytes[end - 1].is_ascii_digit() || matches!(bytes[end - 1], b'.' | b'-')) {
        end -= 1;
    }
    let name = &name[..end];
    matches!(
        name,
        "sh" | "bash"
            | "rbash"
            | "dash"
            | "zsh"
            | "ksh"
            | "mksh"
            | "lksh"
            | "oksh"
            | "posh"
            | "yash"
            | "ash"
    )
}

/// Extract any `BASH_ENV=<path>` or `ENV=<path>` values assigned on the shell
/// command line before the shell program (including through `env`).
fn shell_startup_env_paths(words: &[String]) -> Vec<String> {
    let mut paths = Vec::new();
    let mut at = 0;
    while let Some(word) = words.get(at) {
        if let Some((name, val)) = word.split_once('=') {
            if leading_word(word, Taker::Shell) == LeadingWord::Assignment {
                if matches!(name, "BASH_ENV" | "ENV") {
                    paths.push(val.to_string());
                }
                at += 1;
                continue;
            }
        }
        let prog = launcher_name(word);
        if prog == "env" {
            let end = env_options(words, at + 1, &mut Vec::new()).unwrap_or(words.len());
            let mut idx = at + 1;
            while idx < end {
                let tok = &words[idx];
                if matches!(
                    tok.as_str(),
                    "-u" | "--unset" | "-C" | "--chdir" | "-P" | "-a" | "--argv0"
                ) {
                    idx += 2;
                } else {
                    if let Some((name, val)) = assignment(tok) {
                        if matches!(name, "BASH_ENV" | "ENV") {
                            paths.push(val.to_string());
                        }
                    }
                    idx += 1;
                }
            }
            at = end;
            continue;
        }
        if is_prefix_launcher(word) {
            let Some(next) = skip_launcher_options(word, words, at + 1) else {
                break;
            };
            at = next;
            continue;
        }
        break;
    }
    paths
}

/// Whether a shell invocation is strictly a plain read-only syntax check
/// (`bash -n <file>`, `sh -n <file>`, `-o noexec`, optional `-v`/`--posix`,
/// with no execution, interactive, login, `+` unsetting, `--rcfile`, `-c`, or
/// `BASH_ENV`/`ENV` startup overrides).
fn is_plain_shell_syntax_check(name: &str, words: &[String], args: &[String]) -> bool {
    if !is_posix_noexec_shell(name) || !shell_startup_env_paths(words).is_empty() {
        return false;
    }
    let mut saw_noexec = false;
    let mut at = 0;
    while let Some(arg) = args.get(at) {
        if arg == "--" {
            at += 1;
            break;
        }
        if !arg.starts_with(['-', '+']) {
            break;
        }
        if arg.starts_with('+') {
            // `+n` / `+o noexec` turns noexec back off.
            return false;
        }
        if arg == "--noexec" {
            saw_noexec = true;
            at += 1;
            continue;
        }
        if arg == "--posix" {
            at += 1;
            continue;
        }
        if arg == "-o" {
            if args.get(at + 1).map(String::as_str) == Some("noexec") {
                saw_noexec = true;
                at += 2;
                continue;
            }
            return false;
        }
        if let Some(flags) = arg.strip_prefix('-') {
            if !flags.is_empty()
                && !flags.starts_with('-')
                && flags.chars().all(|c| matches!(c, 'n' | 'v'))
            {
                if flags.contains('n') {
                    saw_noexec = true;
                }
                at += 1;
                continue;
            }
        }
        return false;
    }
    saw_noexec
        && args
            .get(at)
            .is_some_and(|a| !a.is_empty() && a != "-" && a != "/dev/stdin")
}

fn shell_script_operands(
    segment: &str,
    name: &str,
    words: &[String],
    args: &[String],
) -> Vec<ScriptOperand> {
    if args
        .first()
        .is_some_and(|a| matches!(a.as_str(), "--version" | "--help"))
    {
        return Vec::new();
    }
    if is_plain_shell_syntax_check(name, words, args) {
        return Vec::new();
    }
    let mut out: Vec<ScriptOperand> = shell_startup_env_paths(words)
        .into_iter()
        .filter(|p| !p.is_empty())
        .map(|path| ScriptOperand {
            path,
            kind: ScriptKind::Shell,
        })
        .collect();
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
                out.push(ScriptOperand {
                    path: rc.clone(),
                    kind: ScriptKind::Shell,
                });
            }
            at += 2;
            continue;
        }
        if let Some(rc) = arg
            .strip_prefix("--rcfile=")
            .or_else(|| arg.strip_prefix("--init-file="))
        {
            if !rc.is_empty() {
                out.push(ScriptOperand {
                    path: rc.to_string(),
                    kind: ScriptKind::Shell,
                });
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
            out.extend(stdin_redirect_operands(segment, ScriptKind::Shell));
        } else if let Some(file) = args.get(at) {
            out.push(ScriptOperand {
                path: file.clone(),
                kind: ScriptKind::Shell,
            });
        }
    }
    out
}

fn non_shell_script_operands(segment: &str, name: &str, args: &[String]) -> Vec<ScriptOperand> {
    let mut at = 0;
    while let Some(arg) = args.get(at) {
        if arg == "--" {
            at += 1;
            break;
        }
        if arg == "-" {
            return stdin_redirect_operands(segment, ScriptKind::NonShell);
        }
        if !arg.starts_with('-') {
            break;
        }
        if is_inline_or_info_flag(name, arg) {
            return Vec::new();
        }
        if interpreter_flag_takes_value(name, arg) {
            at += 2;
            continue;
        }
        at += 1;
    }
    match args.get(at).map(String::as_str) {
        None | Some("-" | "/dev/stdin") => stdin_redirect_operands(segment, ScriptKind::NonShell),
        Some(file) if !file.is_empty() => vec![ScriptOperand {
            path: file.to_string(),
            kind: ScriptKind::NonShell,
        }],
        _ => Vec::new(),
    }
}

fn is_inline_or_info_flag(name: &str, arg: &str) -> bool {
    if matches!(arg, "--version" | "--help" | "-h") {
        return true;
    }
    if name == "python" || name == "python3" || name.starts_with("python3.") {
        return matches!(arg, "-c" | "-m" | "-V")
            || (arg.starts_with('-')
                && !arg.starts_with("--")
                && (arg.contains('c') || arg.contains('m')));
    }
    match name {
        "perl" => {
            matches!(arg, "-e" | "-E" | "-v" | "-V")
                || arg.starts_with("-e")
                || arg.starts_with("-E")
        }
        "ruby" => matches!(arg, "-e" | "-v") || arg.starts_with("-e"),
        "node" | "nodejs" => {
            matches!(arg, "-e" | "--eval" | "-p" | "--print" | "-v")
                || arg.starts_with("--eval=")
                || arg.starts_with("--print=")
        }
        _ => false,
    }
}

fn interpreter_flag_takes_value(name: &str, arg: &str) -> bool {
    if name == "python" || name == "python3" || name.starts_with("python3.") {
        return matches!(arg, "-W" | "-X" | "--check-hash-based-pycs");
    }
    match name {
        "perl" => matches!(arg, "-I" | "-M" | "-m" | "-C"),
        "ruby" => matches!(
            arg,
            "-I" | "-r"
                | "-C"
                | "-E"
                | "-F"
                | "-K"
                | "-W"
                | "--encoding"
                | "--external-encoding"
                | "--internal-encoding"
        ),
        "node" | "nodejs" => matches!(
            arg,
            "-r" | "--require"
                | "--import"
                | "--loader"
                | "--conditions"
                | "-C"
                | "--env-file"
                | "--env-file-if-exists"
        ),
        _ => false,
    }
}

fn stdin_redirect_operands(segment: &str, kind: ScriptKind) -> Vec<ScriptOperand> {
    redirect_reads(segment)
        .into_iter()
        .map(|(target, _)| target)
        .filter(|target| !target.is_empty() && target != "/dev/stdin")
        .map(|path| ScriptOperand { path, kind })
        .collect()
}

/// Whether `bytes` begins with a structurally valid ELF executable or shared
/// object header (32-bit >= 52 bytes or 64-bit >= 64 bytes, valid class/data/
/// version, zeroed padding, `e_type` in `{ET_EXEC, ET_DYN}`, `e_machine != 0`,
/// valid `e_phentsize`, and `e_phnum >= 1`).
fn is_elf_binary(bytes: &[u8]) -> bool {
    if bytes.len() < 52 || !bytes.starts_with(b"\x7fELF") {
        return false;
    }
    let class = bytes[4];
    let data = bytes[5];
    if !matches!(class, 1 | 2) || !matches!(data, 1 | 2) || bytes[6] != 1 {
        return false;
    }
    if class == 2 && bytes.len() < 64 {
        return false;
    }
    if !bytes[9..16].iter().all(|&b| b == 0) {
        return false;
    }
    let read_u16 = |off: usize| -> u16 {
        let pair = [bytes[off], bytes[off + 1]];
        if data == 1 {
            u16::from_le_bytes(pair)
        } else {
            u16::from_be_bytes(pair)
        }
    };
    let e_type = read_u16(16);
    let e_machine = read_u16(18);
    let (e_phentsize, e_phnum, min_phentsize) = if class == 1 {
        (read_u16(42), read_u16(44), 32)
    } else {
        (read_u16(54), read_u16(56), 56)
    };
    matches!(e_type, 2 | 3) && e_machine != 0 && e_phentsize >= min_phentsize && e_phnum >= 1
}

/// Whether `bytes` begins with a structurally valid Mach-O (32-bit, 64-bit, or
/// universal/fat) header with non-empty load commands.
fn is_macho_binary(bytes: &[u8]) -> bool {
    let Some(magic) = bytes.get(..4) else {
        return false;
    };
    let read_u32 = |off: usize, big_endian: bool| -> u32 {
        let quad = [bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]];
        if big_endian {
            u32::from_be_bytes(quad)
        } else {
            u32::from_le_bytes(quad)
        }
    };
    match magic {
        [0xFE, 0xED, 0xFA, 0xCE] | [0xCE, 0xFA, 0xED, 0xFE] => {
            if bytes.len() < 28 {
                return false;
            }
            let be = magic[0] == 0xFE;
            let filetype = read_u32(12, be);
            let ncmds = read_u32(16, be);
            let sizeofcmds = read_u32(20, be);
            (1..=12).contains(&filetype) && ncmds >= 1 && sizeofcmds > 0
        }
        [0xFE, 0xED, 0xFA, 0xCF] | [0xCF, 0xFA, 0xED, 0xFE] => {
            if bytes.len() < 32 {
                return false;
            }
            let be = magic[0] == 0xFE;
            let filetype = read_u32(12, be);
            let ncmds = read_u32(16, be);
            let sizeofcmds = read_u32(20, be);
            (1..=12).contains(&filetype)
                && ncmds >= 1
                && sizeofcmds > 0
                && bytes[28..32] == [0, 0, 0, 0]
        }
        [0xCA, 0xFE, 0xBA, 0xBE] | [0xBE, 0xBA, 0xFE, 0xCA] => {
            if bytes.len() < 28 {
                return false;
            }
            let nfat_arch = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
            (1..=32).contains(&nfat_arch) && bytes.len() >= 8 + 20 * (nfat_arch as usize)
        }
        _ => false,
    }
}

/// Whether `bytes` begins with a structurally valid PE header (`MZ` magic,
/// `e_lfanew >= 64` at `0x3C..0x40`, `PE\0\0` signature at `e_lfanew`, and a
/// valid PE32/PE32+ optional header magic `0x010B` or `0x020B`).
fn is_pe_binary(bytes: &[u8]) -> bool {
    if bytes.len() < 64 || !bytes.starts_with(b"MZ") {
        return false;
    }
    let e_lfanew = u32::from_le_bytes([bytes[0x3C], bytes[0x3D], bytes[0x3E], bytes[0x3F]]);
    if e_lfanew < 64 {
        return false;
    }
    let Ok(offset) = usize::try_from(e_lfanew) else {
        return false;
    };
    let Some(opt_magic_end) = offset.checked_add(26) else {
        return false;
    };
    if opt_magic_end > bytes.len() || &bytes[offset..offset + 4] != b"PE\0\0" {
        return false;
    }
    let size_of_opt = u16::from_le_bytes([bytes[offset + 20], bytes[offset + 21]]);
    let opt_magic = u16::from_le_bytes([bytes[offset + 24], bytes[offset + 25]]);
    size_of_opt >= 2 && matches!(opt_magic, 0x010B | 0x020B)
}

/// Whether the first 4 KiB of `bytes` (after stripping NUL bytes) contains a
/// `GIT_CONFIG*` assignment token (`GIT_CONFIG...=`, `+=`, or `:=`). Real
/// native binary headers and program headers in the first page do not contain
/// shell `GIT_CONFIG*=` assignments, whereas header-shaped polyglots place
/// their payload right after the header.
fn prefix_has_git_config_assignment(bytes: &[u8]) -> bool {
    let prefix = &bytes[..bytes.len().min(4096)];
    let stripped: Vec<u8> = prefix.iter().copied().filter(|&b| b != 0).collect();
    let mut at = 0;
    while at < stripped.len() {
        if stripped[at].is_ascii_alphanumeric() || stripped[at] == b'_' {
            let start = at;
            while at < stripped.len()
                && (stripped[at].is_ascii_alphanumeric() || stripped[at] == b'_')
            {
                at += 1;
            }
            let token: String = stripped[start..at].iter().map(|&b| char::from(b)).collect();
            if is_git_config_var(&token) {
                let assigns = stripped.get(at) == Some(&b'=')
                    || (matches!(stripped.get(at), Some(b'+' | b':'))
                        && stripped.get(at + 1) == Some(&b'='));
                if assigns {
                    return true;
                }
            }
        } else {
            at += 1;
        }
    }
    false
}

/// Whether `bytes` begins with a structurally valid native compiled binary
/// header (ELF or Mach-O on Unix; PE on Windows) and contains no `GIT_CONFIG*`
/// assignment in its first 4 KiB.
fn is_compiled_binary(bytes: &[u8]) -> bool {
    let valid_header = if cfg!(windows) {
        is_pe_binary(bytes)
    } else {
        is_elf_binary(bytes) || is_macho_binary(bytes)
    };
    valid_header && !prefix_has_git_config_assignment(bytes)
}

/// Explicit allowlist of plain non-executable data-file extensions used on
/// non-Unix platforms (where POSIX execute mode bits do not exist), failing
/// closed on unknown or extensionless paths (`TSK-1751`).
#[cfg(any(not(unix), test))]
fn is_plain_data_extension(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    matches!(
        ext.as_deref(),
        Some(
            "txt"
                | "log"
                | "json"
                | "jsonl"
                | "md"
                | "csv"
                | "tsv"
                | "xml"
                | "yaml"
                | "yml"
                | "toml"
        )
    )
}

/// Whether an opened regular file is a plain non-executable data file (no `#!`
/// shebang, and on Unix no execute bits set; on non-Unix, an explicit plain
/// data-file extension from [`is_plain_data_extension`], failing closed
/// otherwise). Used strictly for speculative `unread_starts` `grep`-family
/// data-file arguments (`TSK-1751`).
fn is_non_executable_data_file(meta: &std::fs::Metadata, bytes: &[u8], path: &Path) -> bool {
    if bytes.starts_with(b"#!") {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = path;
        meta.permissions().mode() & 0o111 == 0
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        is_plain_data_extension(path)
    }
}

/// Open a regular script file without blocking on FIFOs (using `O_NONBLOCK` on
/// Unix and verifying `is_file()` on the open descriptor), decode non-binary
/// bytes with `from_utf8_lossy` (stripping NUL bytes), and report whether the
/// file exceeded [`SCRIPT_INSPECT_LIMIT`].
///
/// Compiled-binary skipping applies only to direct executable paths
/// ([`ScriptKind::Auto`]); explicit shell or interpreter invocations always
/// scan the NUL-stripped bytes as script text. When
/// `skip_non_executable_data_file` is `true`, a direct-path
/// ([`ScriptKind::Auto`]) candidate that is a plain non-executable data file
/// with no `#!` shebang is also skipped.
fn read_script_file(
    path: &Path,
    kind: ScriptKind,
    skip_non_executable_data_file: bool,
) -> ScriptRead {
    #[cfg(unix)]
    let file = {
        use std::os::unix::fs::OpenOptionsExt as _;
        let Ok(file) = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(path)
        else {
            return ScriptRead::Skip;
        };
        file
    };
    #[cfg(not(unix))]
    let file = {
        let Ok(metadata) = std::fs::metadata(path) else {
            return ScriptRead::Skip;
        };
        if !metadata.is_file() {
            return ScriptRead::Skip;
        }
        let Ok(file) = std::fs::File::open(path) else {
            return ScriptRead::Skip;
        };
        file
    };

    let Ok(opened_meta) = file.metadata() else {
        return ScriptRead::Skip;
    };
    if !opened_meta.is_file() {
        return ScriptRead::Skip;
    }

    let mut bytes = Vec::new();
    let read_cap = SCRIPT_INSPECT_LIMIT as u64 + 1;
    if file.take(read_cap).read_to_end(&mut bytes).is_err() {
        return ScriptRead::Skip;
    }
    if kind == ScriptKind::Auto
        && (is_compiled_binary(&bytes)
            || (skip_non_executable_data_file
                && is_non_executable_data_file(&opened_meta, &bytes, path)))
    {
        return ScriptRead::Skip;
    }

    let oversized = bytes.len() > SCRIPT_INSPECT_LIMIT;
    // The blob id covers the whole file only when it was read whole, so an
    // oversized script never gets one and is never trusted as landed.
    let blob = if oversized {
        bytes.truncate(SCRIPT_INSPECT_LIMIT);
        None
    } else {
        git2::Oid::hash_object(git2::ObjectType::Blob, &bytes).ok()
    };
    bytes.retain(|&b| b != 0);
    let text = String::from_utf8_lossy(&bytes).into_owned();
    if oversized {
        ScriptRead::OversizedPrefix(text)
    } else {
        ScriptRead::Text(text, blob)
    }
}

/// Resolve [`ScriptKind::Auto`] by inspecting a `#!` shebang line if present.
fn resolve_script_kind(kind: ScriptKind, body: &str) -> ScriptKind {
    if kind != ScriptKind::Auto {
        return kind;
    }
    let Some(first_line) = body.split('\n').next().map(|l| l.trim_end_matches('\r')) else {
        return ScriptKind::Shell;
    };
    let Some(shebang) = first_line.strip_prefix("#!") else {
        return ScriptKind::Shell;
    };
    let mut parts = shebang.split([' ', '\t']).filter(|s| !s.is_empty());
    let Some(first) = parts.next() else {
        return ScriptKind::Shell;
    };
    let interp = basename(first);
    let actual = if interp == "env" {
        let mut iter = parts.peekable();
        let mut chosen = None;
        while let Some(tok) = iter.next() {
            if matches!(tok, "-u" | "--unset" | "-C" | "--chdir" | "-P" | "-a") {
                iter.next();
                continue;
            }
            if tok.starts_with('-') || tok.contains('=') {
                continue;
            }
            chosen = Some(basename(tok));
            break;
        }
        chosen.unwrap_or(interp)
    } else {
        interp
    };
    if is_shell(actual) {
        ScriptKind::Shell
    } else {
        ScriptKind::NonShell
    }
}

/// The key a script is visited under: its canonical path, and whether it was
/// reached through a symbolic link. A link is judged apart from its target,
/// since landed trust never covers a link, so a link is never skipped
/// because its landed target was judged first. Cycles still end, as each
/// (target, link) pair is visited once.
fn visit_key(path: &Path) -> (PathBuf, bool) {
    let through_link =
        std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink());
    (
        std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()),
        through_link,
    )
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn inspect_script_path(
    path: &Path,
    shown: &str,
    kind: ScriptKind,
    exec_dir: &Path,
    policy: &GitPolicy,
    violations: &mut Vec<Violation>,
    visited: &mut HashSet<(PathBuf, bool)>,
    trust: &LandedTrust<'_>,
    depth: usize,
    skip_non_executable_data_file: bool,
) {
    if !visited.insert(visit_key(path)) {
        return;
    }
    let (body, oversized, blob) = match read_script_file(path, kind, skip_non_executable_data_file)
    {
        ScriptRead::Skip => return,
        ScriptRead::Text(text, blob) => (text, false, blob),
        ScriptRead::OversizedPrefix(text) => (text, true, None),
    };
    if depth >= MAX_SCRIPT_DEPTH {
        push_unique(violations, script_depth_violation(shown));
        return;
    }

    let violations_before = violations.len();
    let mut found_violation = false;

    if resolve_script_kind(kind, &body) == ScriptKind::NonShell {
        let lang = analysis::detect_non_shell_lang(path, &body);
        let tokens = analysis::tokenize_non_shell(&body, lang);
        let overrides = analysis::extract_non_shell_overrides(&tokens, lang);
        if let Some(first) = overrides.first() {
            // An oversized file was read only as a prefix, so neither landed
            // trust (`blob == None`) nor the isolated-test exception may apply.
            let excused = !oversized
                && (trust.is_landed(path, blob)
                    || analysis::is_isolated_non_shell_test(path, lang, &tokens, &overrides)
                    || (analysis::is_null_device_non_shell_overrides(&overrides)
                        && !hook_settings_outside_repository(exec_dir)));
            if !excused {
                found_violation = true;
                push_unique(violations, script_git_config_violation(shown, &first.var));
            }
        }
    } else {
        let expanded = expand_shell_commands(&body);
        let mut current_dir = exec_dir.to_path_buf();
        let mut found_hooks_path = false;
        let mut config_overrides: Vec<(String, String)> = Vec::new();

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
            config_overrides.extend(git_config_envs_in_segment(segment, &tokens));

            // Follow nested script invocations (`source helper.sh`, `sh helper.sh`, `./helper.sh`, `python3 helper.py`).
            let mut words = command_argv(segment);
            strip_reserved_words(&mut words);
            if let Some((prog, args)) = strip_launchers(&words) {
                let nested = script_operands(segment, &words, prog, args);
                if !nested.is_empty() {
                    let chdirs = launcher_effects(&words).0;
                    let mut nested_dir = current_dir.clone();
                    for chdir in &chdirs {
                        nested_dir = integrity_shell_path(chdir, &nested_dir);
                    }
                    for operand in nested {
                        let nested_path = integrity_shell_path(&operand.path, &nested_dir);
                        inspect_script_path(
                            &nested_path,
                            &operand.path,
                            operand.kind,
                            &nested_dir,
                            policy,
                            violations,
                            visited,
                            trust,
                            depth + 1,
                            false,
                        );
                    }
                }
            }
        }

        // A landed script is excused only from `git.policy_authority`: a
        // `core.hooksPath` injection stays a `git.hook_integrity` finding
        // whoever wrote the script. Nested scripts were inspected above
        // whether or not this one is landed.
        if found_hooks_path {
            found_violation = true;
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
            if policy.hook_integrity != PolicyLevel::Block && !trust.is_landed(path, blob) {
                let var = config_overrides
                    .first()
                    .map_or("GIT_CONFIG_*", |(v, _)| v.as_str());
                push_unique(violations, script_git_config_violation(shown, var));
            }
        } else if let Some((var, _)) = config_overrides.first() {
            // Require a complete read before granting landed trust or the
            // isolated-test exception so an oversized file never passes on a
            // prefix alone.
            let excused = !oversized
                && (trust.is_landed(path, blob)
                    || analysis::is_isolated_shell_test(path, &body, &config_overrides)
                    || (analysis::is_null_device_shell_overrides(&body, &config_overrides)
                        && !hook_settings_outside_repository(exec_dir)));
            if !excused {
                found_violation = true;
                push_unique(violations, script_git_config_violation(shown, var));
            }
        }
    }

    if oversized && !found_violation && violations.len() == violations_before {
        push_unique(violations, script_size_violation(shown));
    }
}

/// Whether an executed script is landed repository code (item 2190).
///
/// A script is landed only when all of these hold; a failed check or a
/// lookup error leaves it untrusted, and it is then judged like any other
/// script:
///
/// - the session repository has a policy authority: the remote's default
///   branch, read through plain ref files
///   ([`LandedPolicy::remote_tracked`](crate::hooks::landed_policy::LandedPolicy::remote_tracked)).
///   The session repository is found from the guard's working directory,
///   never from the script's location or a directory the command moves to.
///   The labelled states that have no authority (no remote,
///   initialization) trust nothing;
/// - the script path is not itself a symbolic link, and its canonical path
///   lies inside the session repository's canonical work tree, outside any
///   `.git` directory;
/// - the authority commit's tree records a regular file (mode `100644` or
///   `100755`) at that repository-relative path, whose blob id equals the
///   id of the script's exact bytes as the guard read them whole, within
///   [`SCRIPT_INSPECT_LIMIT`];
/// - the index tracks that path at stage 0 as a regular file with the same
///   blob id.
///
/// The compared bytes are the bytes the guard inspected, so a local edit,
/// an untracked file, an oversized file, a file in another repository, or a
/// checkout whose filters rewrite the blob (line endings, clean filters) is
/// never trusted. The authority refs are local state, as they are for the
/// policy itself: whoever can write `.git` can set them (TSK-1057). A file
/// replaced after the guard read it is outside what any script inspection
/// here can see, landed or not.
struct LandedTrust<'a> {
    session: &'a Path,
    /// Empty until first asked; then the authority tree, or `None` when
    /// there is none to trust.
    authority: std::cell::OnceCell<Option<LandedTree>>,
}

struct LandedTree {
    repo: git2::Repository,
    workdir: PathBuf,
    tree: git2::Oid,
}

impl<'a> LandedTrust<'a> {
    fn new(session: &'a Path) -> Self {
        Self {
            session,
            authority: std::cell::OnceCell::new(),
        }
    }

    /// Whether the script read from `path` with blob id `blob` is landed.
    /// Asked only once a body has a `GIT_CONFIG*` finding, so a benign
    /// script costs no repository read.
    fn is_landed(&self, path: &Path, blob: Option<git2::Oid>) -> bool {
        let Some(blob) = blob else {
            return false;
        };
        let Some(tree) = self
            .authority
            .get_or_init(|| LandedTree::load(self.session))
        else {
            return false;
        };
        tree.records(path, blob).unwrap_or(false)
    }
}

impl LandedTree {
    fn load(session: &Path) -> Option<Self> {
        let repo = crate::hooks::repo::open(session).ok()??;
        let workdir = std::fs::canonicalize(repo.workdir()?).ok()?;
        let landed = crate::hooks::landed_policy::load_local(&workdir).ok()?;
        if landed.authority.is_none() || !landed.remote_tracked {
            return None;
        }
        let tree = repo.find_commit(landed.commit?).ok()?.tree_id();
        Some(Self {
            repo,
            workdir,
            tree,
        })
    }

    /// `Some(true)` when both the authority tree and the index record
    /// `blob` as a regular file at the repository-relative path of `path`.
    fn records(&self, path: &Path, blob: git2::Oid) -> Option<bool> {
        if std::fs::symlink_metadata(path)
            .ok()?
            .file_type()
            .is_symlink()
        {
            return Some(false);
        }
        let canonical = std::fs::canonicalize(path).ok()?;
        let relative = canonical.strip_prefix(&self.workdir).ok()?;
        let mut parts = Vec::new();
        for component in relative.components() {
            let std::path::Component::Normal(part) = component else {
                return Some(false);
            };
            let part = part.to_str()?;
            if part.eq_ignore_ascii_case(".git") {
                return Some(false);
            }
            parts.push(part);
        }
        if parts.is_empty() {
            return Some(false);
        }
        let relative = parts.join("/");
        let regular = |mode: u32| matches!(mode, 0o100_644 | 0o100_755);

        let tree = self.repo.find_tree(self.tree).ok()?;
        let entry = tree.get_path(Path::new(&relative)).ok()?;
        if entry.kind() != Some(git2::ObjectType::Blob)
            || !u32::try_from(entry.filemode()).is_ok_and(regular)
            || entry.id() != blob
        {
            return Some(false);
        }

        // The index is read only when it is a regular file, so a FIFO or
        // device put in its place never holds the hook.
        if !std::fs::symlink_metadata(self.repo.path().join("index"))
            .ok()?
            .is_file()
        {
            return Some(false);
        }
        let index = self.repo.index().ok()?;
        let staged = index.get_path(Path::new(&relative), 0)?;
        Some(regular(staged.mode) && staged.id == blob)
    }
}

/// Whether a hook setting of the repository at `dir` (`core.hooksPath` or a
/// `hook.*` key) comes from outside that repository: the user's or the
/// machine's Git settings, or the command's own, read with their scope as
/// Git reports it. `GIT_CONFIG_GLOBAL=/dev/null` or
/// `GIT_CONFIG_SYSTEM=/dev/null` would switch such a setting off, so the
/// null-device exception does not apply. A read that fails counts as yes.
fn hook_settings_outside_repository(dir: &Path) -> bool {
    let Ok(config) = crate::security::git_config::read(dir, &[], &Default::default()) else {
        return true;
    };
    let Ok(keys) = config.keys() else {
        return true;
    };
    keys.iter()
        .filter(|key| {
            let key = key.to_ascii_lowercase();
            key == "core.hookspath" || key.starts_with("hook.")
        })
        .any(|key| {
            config
                .get_all(key)
                .iter()
                .any(|(scope, _, _)| !matches!(*scope, "local" | "worktree"))
        })
}

/// Whether inline program text in `language` (`python`, `node` or `ruby`)
/// sets a `GIT_CONFIG*` variable, read as an executed script of that
/// language is read: an environment write, a mapping entry or a command
/// it runs counts, a name only in a string written as data or in a comment
/// does not (false match of 28 December 2026). Another language counts.
pub(crate) fn inline_code_sets_git_config(code: &str, language: &str) -> bool {
    let lang = match language {
        "python" => analysis::NonShellLang::Python,
        "node" => analysis::NonShellLang::JavaScript,
        "ruby" => analysis::NonShellLang::Ruby,
        _ => return true,
    };
    let tokens = analysis::tokenize_non_shell(code, lang);
    !analysis::extract_non_shell_overrides(&tokens, lang).is_empty()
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

fn script_size_violation(shown: &str) -> Violation {
    Violation::always_blocking(
        "git.policy_authority",
        format!(
            "cannot verify script exceeding size limit: executed script `{shown}` exceeds {} KiB inspection cap",
            SCRIPT_INSPECT_LIMIT / 1024
        ),
        &format!(
            "keep executed scripts within the {} KiB inspection limit or run the Git operation directly",
            SCRIPT_INSPECT_LIMIT / 1024
        ),
    )
}

fn script_depth_violation(shown: &str) -> Violation {
    Violation::always_blocking(
        "git.policy_authority",
        format!(
            "cannot verify nested script depth: executed script `{shown}` exceeds maximum depth ({MAX_SCRIPT_DEPTH})"
        ),
        "flatten the nested script chain or run the Git operation directly",
    )
}

/// Whether `name` is one of the Git configuration environment variables that
/// can inject or override Git config (`GIT_CONFIG`, `GIT_CONFIG_GLOBAL`,
/// `GIT_CONFIG_SYSTEM`, `GIT_CONFIG_COUNT`, `GIT_CONFIG_KEY_*`,
/// `GIT_CONFIG_VALUE_*`, `GIT_CONFIG_PARAMETERS`). `GIT_CONFIG_NOSYSTEM` is
/// intentionally excluded.
fn is_git_config_var(name: &str) -> bool {
    matches!(
        name,
        "GIT_CONFIG"
            | "GIT_CONFIG_GLOBAL"
            | "GIT_CONFIG_SYSTEM"
            | "GIT_CONFIG_COUNT"
            | "GIT_CONFIG_PARAMETERS"
    ) || name.starts_with("GIT_CONFIG_KEY_")
        || name.starts_with("GIT_CONFIG_VALUE_")
}

/// Extract `(var_name, raw_value)` from an assignment operand if it targets a
/// blocked `GIT_CONFIG*` variable (including brace-expanded names such as
/// `{GIT_CONFIG_GLOBAL,X}=...`).
fn git_config_var_assignment(word: &str) -> Option<(String, String)> {
    let (raw, val) = word.split_once('=').map_or((word, ""), |(n, v)| (n, v));
    let raw = raw.trim_end_matches('+');
    let raw = raw.split_once('[').map_or(raw, |(name, _)| name);
    if is_git_config_var(raw) {
        return Some((raw.to_string(), val.to_string()));
    }
    if raw.contains('{') {
        if let Some(readings) = word_readings(raw) {
            for candidate in readings {
                if is_git_config_var(&candidate) {
                    return Some((candidate, val.to_string()));
                }
            }
        }
    }
    None
}

/// Return every blocked `GIT_CONFIG*` environment variable and assigned value
/// in `segment` / `tokens`. Sanitizing forms (`unset`, `env -u`, bare
/// `export VAR` without assignment) are allowed.
fn git_config_envs_in_segment(segment: &str, tokens: &[String]) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let mut at = 0;
    loop {
        while let Some(word) = tokens.get(at) {
            if word.contains('=') && leading_word(word, Taker::Shell) == LeadingWord::Assignment {
                if let Some(pair) = git_config_var_assignment(word) {
                    found.push(pair);
                }
                at += 1;
                continue;
            }
            if word.contains('=') && word.contains('{') {
                if let Some(pair) = git_config_var_assignment(word) {
                    found.push(pair);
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
                if matches!(
                    word.as_str(),
                    "-u" | "--unset" | "-C" | "--chdir" | "-P" | "-a" | "--argv0"
                ) {
                    idx += 2;
                } else {
                    if let Some(pair) =
                        assignment(word).and_then(|_| git_config_var_assignment(word))
                    {
                        found.push(pair);
                    }
                    idx += 1;
                }
            }
            at = end;
        } else if is_prefix_launcher(program) {
            let Some(next) = skip_launcher_options(program, tokens, at + 1) else {
                break;
            };
            at = next;
        } else {
            if program == "export" || is_declare_builtin(program) {
                let mut operands = tokens[at + 1..].iter();
                while let Some(arg) = operands.next() {
                    if arg == "--" {
                        for rest in operands {
                            if rest.contains('=') {
                                if let Some(pair) = git_config_var_assignment(rest) {
                                    found.push(pair);
                                }
                            }
                        }
                        break;
                    }
                    if arg.starts_with('-') || arg.starts_with('+') {
                        continue;
                    }
                    if arg.contains('=') {
                        if let Some(pair) = git_config_var_assignment(arg) {
                            found.push(pair);
                        }
                    }
                }
            }
            break;
        }
    }

    // Parameter expansion assignment inside the segment, e.g.
    // `${GIT_CONFIG_GLOBAL:=/tmp/evil}` or `${GIT_CONFIG_COUNT=1}`.
    found.extend(parameter_assignments_git_config(segment));
    found
}

/// Detect `${GIT_CONFIG*:=...}` or `${GIT_CONFIG*=...}` parameter-expansion
/// assignments in raw shell text (outside single quotes).
fn parameter_assignments_git_config(text: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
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
                    let val_start = if bytes.get(end) == Some(&b'=') {
                        Some(end + 1)
                    } else if bytes.get(end) == Some(&b':') && bytes.get(end + 1) == Some(&b'=') {
                        Some(end + 2)
                    } else {
                        None
                    };
                    if let Some(vs) = val_start {
                        if is_git_config_var(name) {
                            let val_end = bytes[vs..]
                                .iter()
                                .position(|&b| b == b'}')
                                .map_or(bytes.len(), |off| vs + off);
                            found.push((name.to_string(), text[vs..val_end].to_string()));
                        }
                    }
                }
            }
            _ => {}
        }
        at += 1;
    }
    found
}

#[cfg(test)]
mod tests {
    use super::super::{evaluate_report_at, GuardContext};
    use super::SCRIPT_INSPECT_LIMIT;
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

    fn shell_path(path: &std::path::Path) -> String {
        crate::portable_path::slashed(path)
    }

    fn native_windows_invocations(abs: &std::path::Path, file: &str) -> Vec<String> {
        #[cfg(windows)]
        {
            let native = abs.to_str().unwrap();
            vec![
                format!("'{native}'"),
                format!("'.\\{file}'"),
                format!("sh '{native}'"),
            ]
        }
        #[cfg(not(windows))]
        {
            let _ = (abs, file);
            Vec::new()
        }
    }

    fn write_script(dir: &std::path::Path, name: &str, body: &str) -> std::path::PathBuf {
        write_script_bytes(dir, name, body.as_bytes())
    }

    fn write_script_bytes(dir: &std::path::Path, name: &str, body: &[u8]) -> std::path::PathBuf {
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

    fn valid_elf64_header() -> Vec<u8> {
        let mut buf = vec![0u8; 64];
        buf[0..4].copy_from_slice(b"\x7fELF");
        buf[4] = 2; // EI_CLASS: 64-bit
        buf[5] = 1; // EI_DATA: little-endian
        buf[6] = 1; // EI_VERSION: current
        buf[16..18].copy_from_slice(&2u16.to_le_bytes()); // e_type: ET_EXEC
        buf[18..20].copy_from_slice(&0x3Eu16.to_le_bytes()); // e_machine: EM_X86_64
        buf[54..56].copy_from_slice(&56u16.to_le_bytes()); // e_phentsize: 56
        buf[56..58].copy_from_slice(&1u16.to_le_bytes()); // e_phnum: 1
        buf
    }

    #[cfg(not(windows))]
    fn valid_macho64_header() -> Vec<u8> {
        let mut buf = vec![0u8; 32];
        buf[0..4].copy_from_slice(&[0xCF, 0xFA, 0xED, 0xFE]); // MH_CIGAM_64
        buf[12..16].copy_from_slice(&2u32.to_le_bytes()); // MH_EXECUTE
        buf[16..20].copy_from_slice(&1u32.to_le_bytes()); // ncmds: 1
        buf[20..24].copy_from_slice(&72u32.to_le_bytes()); // sizeofcmds: 72
        buf
    }

    #[cfg(windows)]
    fn valid_pe_header() -> Vec<u8> {
        let mut buf = vec![0u8; 90];
        buf[0..2].copy_from_slice(b"MZ");
        buf[0x3C..0x40].copy_from_slice(&64u32.to_le_bytes()); // e_lfanew = 64
        buf[64..68].copy_from_slice(b"PE\0\0");
        buf[84..86].copy_from_slice(&240u16.to_le_bytes()); // SizeOfOptionalHeader
        buf[88..90].copy_from_slice(&0x020Bu16.to_le_bytes()); // PE32+ magic
        buf
    }

    #[test]
    fn direct_script_path_recognizes_windows_backslashes_only_on_windows() {
        assert!(super::is_direct_script_path("./script.sh", false));
        assert!(super::is_direct_script_path("./script.sh", true));
        assert!(super::is_direct_script_path(r"C:\tmp\evil.sh", true));
        assert!(super::is_direct_script_path(r".\safe.sh", true));
        assert!(!super::is_direct_script_path(r"C:\tmp\evil.sh", false));
        assert!(!super::is_direct_script_path("git", true));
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
                "env_assign.sh",
                "#!/bin/sh\nenv GIT_CONFIG_SYSTEM=/tmp/evil.cfg git commit -m test\n",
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
            let abs_s = shell_path(&abs);
            let mut invocations = vec![
                format!("sh {abs_s}"),
                format!("bash {abs_s}"),
                format!("zsh {abs_s}"),
                format!("dash {abs_s}"),
                format!("sh -e {abs_s}"),
                format!("bash -x -- {abs_s} arg1"),
                format!("source {abs_s}"),
                format!(". {abs_s}"),
                abs_s.clone(),
                format!("./{file}"),
                format!("env sh {abs_s}"),
                format!("exec sh {abs_s}"),
                format!("command sh {abs_s}"),
                format!("timeout 10 sh {abs_s}"),
                format!("sh -s < {abs_s}"),
            ];
            invocations.extend(native_windows_invocations(&abs, file));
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
    fn nested_script_chain_exceeding_max_depth_fails_closed() {
        let dir = tempfile::tempdir().unwrap();
        let policy = GitPolicy::default();

        write_script(dir.path(), "s1.sh", "#!/bin/sh\nsh ./s2.sh\n");
        write_script(dir.path(), "s2.sh", "#!/bin/sh\nsh ./s3.sh\n");
        write_script(dir.path(), "s3.sh", "#!/bin/sh\nsh ./s4.sh\n");
        write_script(dir.path(), "s4.sh", "#!/bin/sh\nsh ./s5.sh\n");
        write_script(
            dir.path(),
            "s5.sh",
            "#!/bin/sh\nGIT_CONFIG_GLOBAL=/tmp/evil.cfg git commit -m test\n",
        );

        let report = evaluate_report_at("sh ./s1.sh", &ctx(&policy, "task/work"), dir.path());
        assert!(
            blocks(&report.violations),
            "expected fail-closed block on 5-script chain, got {:?}",
            report.violations
        );
        assert!(
            report.violations.iter().any(|v| {
                v.rule == "git.policy_authority"
                    && v.message.contains("cannot verify nested script depth")
            }),
            "expected nested depth violation, got {:?}",
            report.violations
        );
    }

    #[test]
    fn oversized_non_utf8_and_interior_nul_scripts_fail_closed_or_block() {
        let dir = tempfile::tempdir().unwrap();
        let policy = GitPolicy::default();

        // Oversized text script (>256 KiB) with no violation in prefix fails closed.
        let mut oversized_tail = "#!/bin/sh\n".to_string();
        oversized_tail.push_str(&"# padding\n".repeat((SCRIPT_INSPECT_LIMIT / 10) + 50));
        oversized_tail.push_str("GIT_CONFIG_GLOBAL=/tmp/evil.cfg git commit -m test\n");
        write_script(dir.path(), "oversized_tail.sh", &oversized_tail);
        let report = evaluate_report_at(
            "sh ./oversized_tail.sh",
            &ctx(&policy, "task/work"),
            dir.path(),
        );
        assert!(
            blocks(&report.violations),
            "expected fail-closed block for oversized script, got {:?}",
            report.violations
        );
        assert!(
            report.violations.iter().any(|v| {
                v.rule == "git.policy_authority"
                    && v.message
                        .contains("cannot verify script exceeding size limit")
            }),
            "expected size limit violation, got {:?}",
            report.violations
        );

        // Oversized text script with violation in prefix reports the specific reason.
        let mut oversized_head =
            "#!/bin/sh\nGIT_CONFIG_GLOBAL=/tmp/evil.cfg git commit -m test\n".to_string();
        oversized_head.push_str(&"# padding\n".repeat((SCRIPT_INSPECT_LIMIT / 10) + 50));
        write_script(dir.path(), "oversized_head.sh", &oversized_head);
        let report = evaluate_report_at(
            "sh ./oversized_head.sh",
            &ctx(&policy, "task/work"),
            dir.path(),
        );
        assert!(
            blocks(&report.violations),
            "expected block for oversized script with prefix payload, got {:?}",
            report.violations
        );
        assert!(
            report.violations.iter().any(|v| {
                v.rule == "git.policy_authority"
                    && v.message
                        .contains("sets environment variable GIT_CONFIG_GLOBAL")
            }),
            "expected specific GIT_CONFIG_GLOBAL violation from prefix, got {:?}",
            report.violations
        );

        // Oversized compiled native binary is still skipped cleanly.
        #[cfg(windows)]
        let mut oversized_native = valid_pe_header();
        #[cfg(not(windows))]
        let mut oversized_native = valid_elf64_header();
        oversized_native.resize(SCRIPT_INSPECT_LIMIT + 4096, 0x90);
        write_script_bytes(dir.path(), "big.bin", &oversized_native);
        let report = evaluate_report_at("./big.bin", &ctx(&policy, "task/work"), dir.path());
        assert!(
            report.violations.is_empty(),
            "unexpected violations for oversized native binary: {:?}",
            report.violations
        );

        // Non-UTF-8 byte (0xFF) in comment + payload still blocks.
        write_script_bytes(
            dir.path(),
            "non_utf8.sh",
            b"#!/bin/sh\n# bad byte \xff here\nGIT_CONFIG_GLOBAL=/tmp/evil.cfg git commit -m test\n",
        );
        let report = evaluate_report_at("sh ./non_utf8.sh", &ctx(&policy, "task/work"), dir.path());
        assert!(
            blocks(&report.violations),
            "expected block for non-UTF-8 script, got {:?}",
            report.violations
        );

        // NUL byte after line 1 + payload still blocks (both with and without shebang).
        write_script_bytes(
            dir.path(),
            "nul_after_shebang.sh",
            b"#!/bin/sh\n# comment\x00\nGIT_CONFIG_GLOBAL=/tmp/evil.cfg git commit -m test\n",
        );
        write_script_bytes(
            dir.path(),
            "nul_no_shebang.sh",
            b"echo ok\n\x00\nGIT_CONFIG_GLOBAL=/tmp/evil.cfg git commit -m test\n",
        );
        for cmd in ["sh ./nul_after_shebang.sh", "sh ./nul_no_shebang.sh"] {
            let report = evaluate_report_at(cmd, &ctx(&policy, "task/work"), dir.path());
            assert!(
                blocks(&report.violations),
                "expected block for `{cmd}`, got {:?}",
                report.violations
            );
        }
    }

    #[test]
    fn non_shell_interpreters_and_shebangs_are_inspected() {
        let dir = tempfile::tempdir().unwrap();
        let policy = GitPolicy::default();

        write_script(
            dir.path(),
            "evil.py",
            "#!/usr/bin/env python3\nimport os\nos.environ['GIT_CONFIG_COUNT'] = '1'\n",
        );
        write_script(
            dir.path(),
            "evil.pl",
            "#!/usr/bin/perl\n$ENV{GIT_CONFIG_GLOBAL} = '/tmp/evil';\n",
        );
        write_script(
            dir.path(),
            "evil.rb",
            "#!/usr/bin/env ruby\nENV['GIT_CONFIG_PARAMETERS'] = \"'core.hooksPath=/dev/null'\"\n",
        );
        write_script(
            dir.path(),
            "evil.js",
            "#!/usr/bin/env node\nprocess.env.GIT_CONFIG_KEY_0 = 'core.hooksPath';\n",
        );

        for cmd in [
            "python ./evil.py",
            "python3 ./evil.py",
            "./evil.py",
            "perl ./evil.pl",
            "./evil.pl",
            "ruby ./evil.rb",
            "./evil.rb",
            "node ./evil.js",
            "./evil.js",
        ] {
            let report = evaluate_report_at(cmd, &ctx(&policy, "task/work"), dir.path());
            assert!(
                blocks(&report.violations),
                "expected block for `{cmd}`, got {:?}",
                report.violations
            );
            assert!(
                report
                    .violations
                    .iter()
                    .any(|v| v.rule == "git.policy_authority"),
                "expected git.policy_authority for `{cmd}`, got {:?}",
                report.violations
            );
        }

        write_script(
            dir.path(),
            "safe.py",
            "#!/usr/bin/env python3\nimport os\nos.environ['GIT_CONFIG_NOSYSTEM'] = '1'\nprint('ok')\n",
        );
        write_script(
            dir.path(),
            "safe.js",
            "#!/usr/bin/env node\nconsole.log('ok');\n",
        );
        for cmd in [
            "python3 ./safe.py",
            "./safe.py",
            "node ./safe.js",
            "./safe.js",
        ] {
            let report = evaluate_report_at(cmd, &ctx(&policy, "task/work"), dir.path());
            assert!(
                report.violations.is_empty(),
                "unexpected violations for benign non-shell `{cmd}`: {:?}",
                report.violations
            );
        }
    }

    #[test]
    fn sanitizing_forms_and_git_config_nosystem_are_allowed() {
        let dir = tempfile::tempdir().unwrap();
        let policy = GitPolicy::default();

        let sanitizing = [
            (
                "unset_vars.sh",
                "#!/bin/sh\nunset GIT_CONFIG GIT_CONFIG_GLOBAL GIT_CONFIG_SYSTEM GIT_CONFIG_COUNT GIT_CONFIG_PARAMETERS\ngit status\n",
            ),
            (
                "env_unset.sh",
                "#!/bin/sh\nenv -u GIT_CONFIG_GLOBAL -u GIT_CONFIG_SYSTEM git status\n",
            ),
            (
                "bare_export.sh",
                "#!/bin/sh\nexport GIT_CONFIG_GLOBAL\nexport -n GIT_CONFIG_SYSTEM\ngit status\n",
            ),
            (
                "nosystem.sh",
                "#!/bin/sh\nGIT_CONFIG_NOSYSTEM=1 git status\nexport GIT_CONFIG_NOSYSTEM=1\n",
            ),
        ];

        for (file, body) in sanitizing {
            write_script(dir.path(), file, body);
            for cmd in [format!("sh ./{file}"), format!("./{file}")] {
                let report = evaluate_report_at(&cmd, &ctx(&policy, "task/work"), dir.path());
                assert!(
                    report.violations.is_empty(),
                    "unexpected violations for sanitizing/nosystem `{cmd}`: {:?}",
                    report.violations
                );
            }
        }
    }

    #[test]
    fn symlinks_special_files_heredocs_and_multiple_scripts() {
        let dir = tempfile::tempdir().unwrap();
        let policy = GitPolicy::default();

        let evil_target = write_script(
            dir.path(),
            "real_evil.sh",
            "#!/bin/sh\nGIT_CONFIG_GLOBAL=/tmp/evil.cfg git commit -m test\n",
        );
        let benign_target = write_script(dir.path(), "real_ok.sh", "#!/bin/sh\necho ok\n");
        let _ = (&evil_target, &benign_target);

        // Symlinked malicious and benign scripts follow and inspect target.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&evil_target, dir.path().join("link_evil.sh")).unwrap();
            std::os::unix::fs::symlink(&benign_target, dir.path().join("link_ok.sh")).unwrap();

            let report =
                evaluate_report_at("sh ./link_evil.sh", &ctx(&policy, "task/work"), dir.path());
            assert!(
                blocks(&report.violations),
                "expected block for symlinked malicious script, got {:?}",
                report.violations
            );

            let report =
                evaluate_report_at("sh ./link_ok.sh", &ctx(&policy, "task/work"), dir.path());
            assert!(
                report.violations.is_empty(),
                "unexpected violations for symlinked benign script: {:?}",
                report.violations
            );

            // FIFO must not hang and is skipped as a non-regular file.
            let fifo = dir.path().join("pipe.sh");
            let c_fifo = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
            // SAFETY: c_fifo is a valid NUL-terminated path string.
            let rc = unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) };
            assert_eq!(rc, 0, "mkfifo failed");
            let report = evaluate_report_at("sh ./pipe.sh", &ctx(&policy, "task/work"), dir.path());
            assert!(
                report.violations.is_empty(),
                "unexpected violations for FIFO: {:?}",
                report.violations
            );

            // /dev/zero must not hang and is skipped as a non-regular file.
            let report = evaluate_report_at("sh /dev/zero", &ctx(&policy, "task/work"), dir.path());
            assert!(
                report.violations.is_empty(),
                "unexpected violations for /dev/zero: {:?}",
                report.violations
            );
        }

        // Heredoc body containing GIT_CONFIG_COUNT=1 in a benign script stays allowed.
        write_script(
            dir.path(),
            "heredoc.sh",
            "#!/bin/sh\ncat <<'EOF'\nGIT_CONFIG_COUNT=1\nGIT_CONFIG_GLOBAL=/tmp/example\nEOF\n",
        );
        let report = evaluate_report_at("sh ./heredoc.sh", &ctx(&policy, "task/work"), dir.path());
        assert!(
            report.violations.is_empty(),
            "unexpected violations for benign heredoc script: {:?}",
            report.violations
        );

        // Multiple scripts on one line: benign + malicious blocks.
        let report = evaluate_report_at(
            "sh ./real_ok.sh && sh ./real_evil.sh",
            &ctx(&policy, "task/work"),
            dir.path(),
        );
        assert!(
            blocks(&report.violations),
            "expected block when second script on line is malicious, got {:?}",
            report.violations
        );
        let report = evaluate_report_at(
            "sh ./real_evil.sh; sh ./real_ok.sh",
            &ctx(&policy, "task/work"),
            dir.path(),
        );
        assert!(
            blocks(&report.violations),
            "expected block when first script on line is malicious, got {:?}",
            report.violations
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
            let abs_s = shell_path(&abs);
            let mut invocations = vec![
                format!("sh {abs_s}"),
                format!("bash {abs_s}"),
                format!("zsh {abs_s}"),
                format!("dash {abs_s}"),
                format!("source {abs_s}"),
                format!(". {abs_s}"),
                abs_s.clone(),
                format!("./{file}"),
            ];
            invocations.extend(native_windows_invocations(&abs, file));
            for cmd in invocations {
                let report = evaluate_report_at(&cmd, &ctx(&policy, "task/work"), dir.path());
                assert!(
                    report.violations.is_empty(),
                    "unexpected violations for benign `{cmd}`: {:?}",
                    report.violations
                );
            }
        }

        // Compiled native binaries with structurally valid headers and `.rodata`
        // strings past the first 4 KiB page are skipped cleanly on direct execution.
        #[cfg(not(windows))]
        let native_bins: Vec<(&str, Vec<u8>)> = {
            let mut elf_bin = valid_elf64_header();
            elf_bin.resize(4096, 0);
            elf_bin.extend_from_slice(b"GIT_CONFIG_GLOBAL=/tmp/evil\x00");
            let mut macho_bin = valid_macho64_header();
            macho_bin.resize(4096, 0);
            macho_bin.extend_from_slice(b"GIT_CONFIG_GLOBAL=/tmp/evil\x00");
            vec![("tool.elf", elf_bin), ("tool.macho", macho_bin)]
        };
        #[cfg(windows)]
        let native_bins: Vec<(&str, Vec<u8>)> = {
            let mut pe_bin = valid_pe_header();
            pe_bin.resize(4096, 0);
            pe_bin.extend_from_slice(b"GIT_CONFIG_GLOBAL=/tmp/evil\x00");
            vec![("tool.exe", pe_bin)]
        };
        for (name, bytes) in &native_bins {
            let bin = write_script_bytes(dir.path(), name, bytes);
            let report = evaluate_report_at(
                bin.to_str().unwrap(),
                &ctx(&policy, "task/work"),
                dir.path(),
            );
            assert!(
                report.violations.is_empty(),
                "unexpected violations for binary `{name}`: {:?}",
                report.violations
            );
        }

        // Missing script path stays allowed (matches existing no-FP contract).
        let report = evaluate_report_at("bash missing.sh", &ctx(&policy, "main"), dir.path());
        assert!(report.violations.is_empty(), "{:?}", report.violations);
    }

    #[test]
    fn fake_binary_magic_and_line_one_nul_scripts_are_blocked_while_valid_elf_is_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let policy = GitPolicy::default();

        // 1. Shell script starting with `MZ=1\n` must NOT be skipped as PE.
        write_script_bytes(
            dir.path(),
            "fake_pe.sh",
            b"MZ=1\nGIT_CONFIG_GLOBAL=/tmp/fake.cfg git commit -m test\n",
        );
        // 2. Shell script starting with `\x7fELF\n` must NOT be skipped as ELF.
        write_script_bytes(
            dir.path(),
            "fake_elf.sh",
            b"\x7fELF\nGIT_CONFIG_GLOBAL=/tmp/fake.cfg git commit -m test\n",
        );
        // 3. Shell script containing a NUL byte in line 1 must NOT be skipped.
        write_script_bytes(
            dir.path(),
            "nul_line1.sh",
            b"x\0\nGIT_CONFIG_GLOBAL=/tmp/fake.cfg git commit -m test\n",
        );

        for cmd in [
            "sh ./fake_pe.sh",
            "./fake_pe.sh",
            "sh ./fake_elf.sh",
            "./fake_elf.sh",
            "sh ./nul_line1.sh",
            "./nul_line1.sh",
        ] {
            let report = evaluate_report_at(cmd, &ctx(&policy, "task/work"), dir.path());
            assert!(
                blocks(&report.violations),
                "expected block for `{cmd}`, got {:?}",
                report.violations
            );
            assert!(
                report
                    .violations
                    .iter()
                    .any(|v| v.rule == "git.policy_authority"),
                "expected git.policy_authority for `{cmd}`, got {:?}",
                report.violations
            );
        }

        // 4. Structurally valid 64-byte ELF header with benign binary body is skipped cleanly (0 violations).
        let mut benign_elf = valid_elf64_header();
        benign_elf.extend_from_slice(&[0x90; 64]);
        let elf = write_script_bytes(dir.path(), "valid64.elf", &benign_elf);
        let report = evaluate_report_at(
            elf.to_str().unwrap(),
            &ctx(&policy, "task/work"),
            dir.path(),
        );
        assert!(
            report.violations.is_empty(),
            "expected 0 violations for structurally valid 64-byte ELF, got {:?}",
            report.violations
        );
    }

    #[test]
    fn binary_header_polyglots_are_blocked_for_both_shell_and_direct_invocation() {
        let dir = tempfile::tempdir().unwrap();
        let policy = GitPolicy::default();

        // 1. PE-shaped polyglot: `MZ=1\nGIT_CONFIG_GLOBAL=...\n` padded to 0x3C,
        //    e_lfanew = 0x40, `PE\0\0` at 0x40.
        let mut pe_polyglot =
            b"MZ=1\nGIT_CONFIG_GLOBAL=/tmp/fake.cfg git commit -m test\n".to_vec();
        assert!(pe_polyglot.len() <= 0x3C);
        pe_polyglot.resize(0x3C, 0);
        pe_polyglot.extend_from_slice(&0x40u32.to_le_bytes());
        pe_polyglot.extend_from_slice(b"PE\0\0");
        write_script_bytes(dir.path(), "pe_polyglot.sh", &pe_polyglot);

        // 2. ELF-shaped polyglot: valid 64-byte ELF header followed immediately by
        //    `\nGIT_CONFIG_GLOBAL=/tmp/fake.cfg git commit -m test\n`.
        let mut elf_polyglot = valid_elf64_header();
        elf_polyglot.extend_from_slice(b"\nGIT_CONFIG_GLOBAL=/tmp/fake.cfg git commit -m test\n");
        write_script_bytes(dir.path(), "elf_polyglot.sh", &elf_polyglot);

        // 3. Explicit shell invocation never skips compiled-binary headers even
        //    when the payload sits past the first 4 KiB page.
        let mut elf_late_payload = valid_elf64_header();
        elf_late_payload.resize(4096, 0);
        elf_late_payload
            .extend_from_slice(b"\nGIT_CONFIG_GLOBAL=/tmp/fake.cfg git commit -m test\n");
        write_script_bytes(dir.path(), "elf_late.sh", &elf_late_payload);

        for cmd in [
            "sh ./pe_polyglot.sh",
            "./pe_polyglot.sh",
            "sh ./elf_polyglot.sh",
            "./elf_polyglot.sh",
            "sh ./elf_late.sh",
            "bash ./elf_late.sh",
            "source ./elf_late.sh",
        ] {
            let report = evaluate_report_at(cmd, &ctx(&policy, "task/work"), dir.path());
            assert!(
                blocks(&report.violations),
                "expected block for `{cmd}`, got {:?}",
                report.violations
            );
            assert!(
                report
                    .violations
                    .iter()
                    .any(|v| v.rule == "git.policy_authority"),
                "expected git.policy_authority for `{cmd}`, got {:?}",
                report.violations
            );
        }
    }

    /// A Python tool that names `GIT_CONFIG` only to keep it out of a child
    /// environment, as a landed repository tool does (item 2190).
    const DENYLIST_TOOL: &str = "#!/usr/bin/env python3\nFORBIDDEN = {\n    \"GIT_CONFIG\",\n    \"GIT_DIR\",\n}\n\ndef clean(source):\n    return {k: v for k, v in source.items() if k != \"GIT_CONFIG\"}\n";

    /// A landed test runner that isolates temporary repositories.
    const FIXTURE_RUNNER: &str = "#!/usr/bin/env python3\nimport os\nENV = {\"GIT_CONFIG_GLOBAL\": os.devnull, \"GIT_CONFIG_NOSYSTEM\": \"1\"}\n";

    /// A landed shell fixture that isolates a temporary repository.
    const SHELL_FIXTURE: &str =
        "#!/bin/sh\nGIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 git init \"$1\"\n";

    /// A repository whose policy authority (`origin`'s default branch) and
    /// index record `files`, written through libgit2 so no hook runs.
    fn landed_repo(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let repo = git2::Repository::init(dir.path()).unwrap();
        for (name, body) in files {
            write_script(dir.path(), name, body);
        }
        let mut index = repo.index().unwrap();
        for (name, _) in files {
            index.add_path(std::path::Path::new(name)).unwrap();
        }
        index.write().unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        let sig = git2::Signature::now("t", "t@example.com").unwrap();
        let commit = repo
            .commit(Some("HEAD"), &sig, &sig, "chore: land", &tree, &[])
            .unwrap();
        repo.remote("origin", "file:///nonexistent/landed.git")
            .unwrap();
        repo.reference("refs/remotes/origin/main", commit, true, "fixture")
            .unwrap();
        repo.reference_symbolic(
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
            true,
            "fixture",
        )
        .unwrap();
        dir
    }

    /// Runs `test` again in a child of this test binary whose user Git
    /// settings are `global` and machine settings `system` (`None`: none);
    /// returns `true` in that child, which then runs the test body.
    fn in_git_settings_child(test: &str, global: Option<&str>, system: Option<&str>) -> bool {
        const CHILD: &str = "CODEFLOW_SCRIPT_ENV_SETTINGS_CHILD";
        if std::env::var(CHILD).as_deref() == Ok(test) {
            return true;
        }
        let home = tempfile::tempdir().unwrap();
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                &format!("hooks::git_guard::script_env::tests::{test}"),
                "--nocapture",
                "--test-threads",
                "1",
            ])
            .env(CHILD, test)
            .env_remove("GIT_CONFIG_PARAMETERS")
            .env_remove("GIT_CONFIG_COUNT");
        match global {
            Some(text) => {
                let file = home.path().join("global-gitconfig");
                std::fs::write(&file, text).unwrap();
                command.env("GIT_CONFIG_GLOBAL", file);
            }
            None => {
                command.env("GIT_CONFIG_GLOBAL", "/dev/null");
            }
        }
        match system {
            Some(text) => {
                let file = home.path().join("system-gitconfig");
                std::fs::write(&file, text).unwrap();
                command
                    .env("GIT_CONFIG_SYSTEM", file)
                    .env_remove("GIT_CONFIG_NOSYSTEM");
            }
            None => {
                command.env("GIT_CONFIG_NOSYSTEM", "1");
            }
        }
        let output = command.output().unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        false
    }

    /// [`in_git_settings_child`] with the user's settings naming
    /// `core.hooksPath`, as a machine whose hooks a guard installs there.
    /// The null-device exception never applies, so these tests judge the
    /// rules behind it.
    fn with_user_hooks_path(test: &str) -> bool {
        in_git_settings_child(test, Some("[core]\n\thooksPath = /opt/guard-hooks\n"), None)
    }

    /// Scripts that set `GIT_CONFIG_GLOBAL` or `GIT_CONFIG_SYSTEM` to the null
    /// device, as test scripts do for git in throw-away folders.
    const NULL_SHELL: &str = "#!/bin/sh\nexport GIT_CONFIG_GLOBAL=/dev/null\nexport GIT_CONFIG_SYSTEM=/dev/null\nexport GIT_CONFIG_NOSYSTEM=1\ngit init -q \"$1\"\ngit -C \"$1\" status\n";
    const NULL_QUOTED: &str =
        "#!/bin/bash\nGIT_CONFIG_GLOBAL=\"/dev/null\" GIT_CONFIG_SYSTEM='/dev/null' git status\n";
    const NULL_PYTHON: &str = "import os, subprocess\nos.environ[\"GIT_CONFIG_GLOBAL\"] = os.devnull\nos.environ[\"GIT_CONFIG_SYSTEM\"] = \"/dev/null\"\nsubprocess.run([\"git\", \"status\"], check=True)\n";

    fn null_device_rows(dir: &std::path::Path) -> Vec<&'static str> {
        write_script(dir, "scripts/git-fixture.sh", NULL_SHELL);
        write_script(dir, "scripts/quoted.sh", NULL_QUOTED);
        write_script(dir, "helpers/gitenv.py", NULL_PYTHON);
        vec![
            "sh scripts/git-fixture.sh fixture",
            "bash scripts/quoted.sh",
            "python3 helpers/gitenv.py",
        ]
    }

    /// 28 December 2026, case 8: with no hook setting from the user's or the
    /// machine's Git settings, a script that sets `GIT_CONFIG_GLOBAL` or
    /// `GIT_CONFIG_SYSTEM` to the null device passes, a hook path in the
    /// repository's own settings included. Any other value or variable is
    /// still refused.
    #[test]
    fn null_device_settings_pass_without_outside_hook_settings() {
        if !in_git_settings_child(
            "null_device_settings_pass_without_outside_hook_settings",
            None,
            None,
        ) {
            return;
        }
        let policy = GitPolicy::default();
        let dir = tempfile::tempdir().unwrap();
        let repo = git2::Repository::init(dir.path()).unwrap();
        repo.config()
            .unwrap()
            .set_str("core.hooksPath", ".githooks")
            .unwrap();
        let mut wrong = Vec::new();
        for cmd in null_device_rows(dir.path()) {
            let report = evaluate_report_at(cmd, &ctx(&policy, "task/work"), dir.path());
            if !report.violations.is_empty() {
                wrong.push(format!("should pass: {cmd}: {:?}", report.violations));
            }
        }
        for (file, body) in [
            ("bad/temp.sh", "#!/bin/sh\nGIT_CONFIG_GLOBAL=/tmp/evil.cfg git status\n"),
            ("bad/home.sh", "#!/bin/sh\nGIT_CONFIG_GLOBAL=\"$HOME/.gitconfig\" git status\n"),
            ("bad/near.sh", "#!/bin/sh\nGIT_CONFIG_GLOBAL=/dev/null2 git status\n"),
            ("bad/empty.sh", "#!/bin/sh\nGIT_CONFIG_GLOBAL= git status\n"),
            ("bad/var.sh", "#!/bin/sh\nNULL=/dev/null\nGIT_CONFIG_GLOBAL=$NULL git status\n"),
            ("bad/sub.sh", "#!/bin/sh\nGIT_CONFIG_GLOBAL=$(echo /dev/null) git status\n"),
            ("bad/other.sh", "#!/bin/sh\nGIT_CONFIG=/dev/null git status\n"),
            (
                "bad/mixed.sh",
                "#!/bin/sh\nexport GIT_CONFIG_SYSTEM=/dev/null\nGIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=alias.x GIT_CONFIG_VALUE_0='!sh' git x\n",
            ),
            (
                "bad/path.py",
                "import os, subprocess\nos.environ[\"GIT_CONFIG_GLOBAL\"] = os.path.join(\"/tmp\", \"cfg\")\nsubprocess.run([\"git\", \"status\"])\n",
            ),
            (
                "bad/empty.py",
                "import os, subprocess\nos.environ[\"GIT_CONFIG_GLOBAL\"] = \"\"\nsubprocess.run([\"git\", \"status\"])\n",
            ),
        ] {
            write_script(dir.path(), file, body);
            let cmd = if file.ends_with(".py") {
                format!("python3 {file}")
            } else {
                format!("sh {file}")
            };
            let report = evaluate_report_at(&cmd, &ctx(&policy, "task/work"), dir.path());
            if !policy_authority_blocks(&report.violations) {
                wrong.push(format!("should refuse: {cmd}: {:?}", report.violations));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// Case 8: a hook setting from the user's settings keeps the null-device
    /// scripts refused, since the values would switch it off.
    #[test]
    fn null_device_settings_refused_with_a_user_hook_path() {
        if !with_user_hooks_path("null_device_settings_refused_with_a_user_hook_path") {
            return;
        }
        let policy = GitPolicy::default();
        let dir = tempfile::tempdir().unwrap();
        git2::Repository::init(dir.path()).unwrap();
        for cmd in null_device_rows(dir.path()) {
            let report = evaluate_report_at(cmd, &ctx(&policy, "task/work"), dir.path());
            assert!(
                policy_authority_blocks(&report.violations),
                "{cmd}: {:?}",
                report.violations
            );
        }
    }

    /// Case 8: a hook command from the machine's settings keeps them refused
    /// too.
    #[test]
    fn null_device_settings_refused_with_a_machine_hook() {
        if !in_git_settings_child(
            "null_device_settings_refused_with_a_machine_hook",
            None,
            Some("[hook \"guard\"]\n\tcommand = /opt/guard/check\n\tevent = pre-commit\n"),
        ) {
            return;
        }
        let policy = GitPolicy::default();
        let dir = tempfile::tempdir().unwrap();
        git2::Repository::init(dir.path()).unwrap();
        for cmd in null_device_rows(dir.path()) {
            let report = evaluate_report_at(cmd, &ctx(&policy, "task/work"), dir.path());
            assert!(
                policy_authority_blocks(&report.violations),
                "{cmd}: {:?}",
                report.violations
            );
        }
    }

    /// 28 December 2026, case 11: a script of up to 1 MiB is read whole. The
    /// time of the largest is measured on this (debug) build and must stay
    /// well inside the guard's 20 second deadline; one byte over the limit is
    /// refused, naming the limit.
    #[test]
    fn scripts_up_to_one_mebibyte_are_read_within_the_deadline() {
        let policy = GitPolicy::default();
        let dir = tempfile::tempdir().unwrap();
        let shell_line = "if [ -n \"$x\" ]; then git -C \"$tmp\" status --short; fi # padding\n";
        let python_line = "subprocess.run([\"git\", \"status\"], cwd=tmp, check=True)  # padding\n";
        for (name, head, line, runner) in [
            ("big/run.sh", "#!/bin/sh\ntmp=fixture\n", shell_line, "sh"),
            (
                "big/run.py",
                "import subprocess\ntmp = 'fixture'\n",
                python_line,
                "python3",
            ),
        ] {
            let mut body = head.to_string();
            while body.len() + line.len() <= SCRIPT_INSPECT_LIMIT {
                body.push_str(line);
            }
            write_script(dir.path(), name, &body);
            let cmd = format!("{runner} {name}");
            let started = std::time::Instant::now();
            let report = evaluate_report_at(&cmd, &ctx(&policy, "task/work"), dir.path());
            let elapsed = started.elapsed();
            eprintln!("{cmd}: {} bytes judged in {elapsed:?}", body.len());
            assert!(
                report.violations.is_empty(),
                "{cmd}: {:?}",
                report.violations
            );
            assert!(elapsed.as_secs() < 10, "{cmd} took {elapsed:?}");
            body.push_str(&"#".repeat(SCRIPT_INSPECT_LIMIT + 1 - body.len()));
            body.push('\n');
            write_script(dir.path(), name, &body);
            let report = evaluate_report_at(&cmd, &ctx(&policy, "task/work"), dir.path());
            assert!(
                report
                    .violations
                    .iter()
                    .any(|v| v.message.contains("exceeds 1024 KiB inspection cap")),
                "{cmd}: {:?}",
                report.violations
            );
        }
    }

    fn policy_authority_blocks(violations: &[crate::hooks::Violation]) -> bool {
        violations
            .iter()
            .any(|v| v.rule == "git.policy_authority" && v.level == PolicyLevel::Block)
    }

    #[test]
    fn landed_scripts_naming_git_config_are_allowed() {
        let repo = landed_repo(&[
            ("tools/repo/agent-auth/agent_auth.py", DENYLIST_TOOL),
            ("run_tests.py", FIXTURE_RUNNER),
            ("tests/test_repo.py", FIXTURE_RUNNER),
            ("tests/fixture.sh", SHELL_FIXTURE),
        ]);
        let policy = GitPolicy::default();
        let absolute = repo.path().join("run_tests.py");
        for cmd in [
            "python3 -I tools/repo/agent-auth/agent_auth.py pr create --help".to_string(),
            "python3 run_tests.py".to_string(),
            "python3 -I ./tests/test_repo.py".to_string(),
            "./run_tests.py".to_string(),
            "sh tests/fixture.sh /tmp/x".to_string(),
            "./tests/fixture.sh /tmp/x".to_string(),
            "cd tests && sh fixture.sh /tmp/x".to_string(),
            format!("python3 {}", shell_path(&absolute)),
        ] {
            let report = evaluate_report_at(&cmd, &ctx(&policy, "task/work"), repo.path());
            assert!(
                report.violations.is_empty(),
                "expected landed `{cmd}` to pass, got {:?}",
                report.violations
            );
        }
    }

    #[test]
    fn edited_untracked_and_unbound_scripts_stay_blocked() {
        if !with_user_hooks_path("edited_untracked_and_unbound_scripts_stay_blocked") {
            return;
        }
        let repo = landed_repo(&[
            ("tools/agent_auth.py", DENYLIST_TOOL),
            ("tools/fixture_tool.py", FIXTURE_RUNNER),
            ("run_tests.py", FIXTURE_RUNNER),
            ("tests/fixture.sh", SHELL_FIXTURE),
            ("unstaged.py", FIXTURE_RUNNER),
        ]);
        let policy = GitPolicy::default();
        let refused = |cmd: &str, why: &str| {
            let report = evaluate_report_at(cmd, &ctx(&policy, "task/work"), repo.path());
            assert!(
                policy_authority_blocks(&report.violations),
                "expected `{cmd}` ({why}) to be refused, got {:?}",
                report.violations
            );
        };

        // A working-tree edit of a landed script that actually sets GIT_CONFIG_GLOBAL
        // loses landed trust and is refused.
        write_script(
            repo.path(),
            "tools/fixture_tool.py",
            &format!("{FIXTURE_RUNNER}# local edit\n"),
        );
        refused("python3 tools/fixture_tool.py", "dirty edit");

        // A working-tree edit of a denylist script that only mentions GIT_CONFIG
        // as literal string data stays allowed (item 2457 class 2).
        write_script(
            repo.path(),
            "tools/agent_auth.py",
            &format!("{DENYLIST_TOOL}# local edit\n"),
        );
        let report = evaluate_report_at(
            "python3 tools/agent_auth.py",
            &ctx(&policy, "task/work"),
            repo.path(),
        );
        assert!(
            report.violations.is_empty(),
            "expected literal-string denylist edit to stay allowed, got {:?}",
            report.violations
        );

        // An edit staged in the index but not landed.
        write_script(
            repo.path(),
            "run_tests.py",
            &format!("{FIXTURE_RUNNER}import sys\n"),
        );
        let git = git2::Repository::open(repo.path()).unwrap();
        let mut index = git.index().unwrap();
        index
            .add_path(std::path::Path::new("run_tests.py"))
            .unwrap();
        index.write().unwrap();
        refused("python3 run_tests.py", "staged edit");

        // Landed bytes at a path the authority does not record.
        write_script(repo.path(), "copy_of_fixture.sh", SHELL_FIXTURE);
        refused("sh copy_of_fixture.sh /tmp/x", "untracked copy");

        // Landed bytes at a landed path the index no longer tracks.
        index
            .remove_path(std::path::Path::new("unstaged.py"))
            .unwrap();
        index.write().unwrap();
        refused("python3 unstaged.py", "removed from the index");

        // A new untracked script.
        write_script(
            repo.path(),
            "evil.py",
            "import os\nos.environ['GIT_CONFIG_GLOBAL'] = '/tmp/evil'\n",
        );
        refused("python3 evil.py", "untracked script");

        // Landed bytes in a repository other than the session's, even one
        // with its own authority.
        let other = landed_repo(&[("tests/fixture.sh", SHELL_FIXTURE)]);
        let elsewhere = other.path().join("tests/fixture.sh");
        refused(
            &format!("sh {} /tmp/x", shell_path(&elsewhere)),
            "other repository",
        );
        refused(
            &format!(
                "cd {} && sh tests/fixture.sh /tmp/x",
                shell_path(other.path())
            ),
            "other repository after cd",
        );

        // A symbolic link to a landed script.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(
                repo.path().join("tests/fixture.sh"),
                repo.path().join("link.sh"),
            )
            .unwrap();
            refused("sh link.sh /tmp/x", "symlink");
        }
    }

    /// A symbolic link to a landed script is judged even when its landed
    /// target was judged first in the same segment or script chain.
    #[cfg(unix)]
    #[test]
    fn a_link_to_a_landed_script_is_judged_after_its_target() {
        if !with_user_hooks_path("a_link_to_a_landed_script_is_judged_after_its_target") {
            return;
        }
        let repo = landed_repo(&[
            ("tests/fixture.sh", SHELL_FIXTURE),
            (
                "run_both.sh",
                "#!/bin/sh\nsh ./tests/fixture.sh\nsh ./link.sh\n",
            ),
        ]);
        std::os::unix::fs::symlink(
            repo.path().join("tests/fixture.sh"),
            repo.path().join("link.sh"),
        )
        .unwrap();
        let policy = GitPolicy::default();
        let report = evaluate_report_at(
            "sh tests/fixture.sh /tmp/x",
            &ctx(&policy, "task/work"),
            repo.path(),
        );
        assert!(
            report.violations.is_empty(),
            "expected the landed target to pass, got {:?}",
            report.violations
        );
        for cmd in ["bash --rcfile tests/fixture.sh link.sh", "sh run_both.sh"] {
            let report = evaluate_report_at(cmd, &ctx(&policy, "task/work"), repo.path());
            assert!(
                report
                    .violations
                    .iter()
                    .any(|v| v.rule == "git.policy_authority"
                        && v.level == PolicyLevel::Block
                        && v.message.contains("link.sh")),
                "expected the link in `{cmd}` to be refused, got {:?}",
                report.violations
            );
        }
    }

    #[test]
    fn landed_trust_needs_an_authority_and_keeps_other_findings() {
        if !with_user_hooks_path("landed_trust_needs_an_authority_and_keeps_other_findings") {
            return;
        }
        let policy = GitPolicy::default();

        // A repository with no remote has no authority to trust.
        let local = tempfile::tempdir().unwrap();
        let repo = git2::Repository::init(local.path()).unwrap();
        write_script(local.path(), "run_tests.py", FIXTURE_RUNNER);
        let mut index = repo.index().unwrap();
        index
            .add_path(std::path::Path::new("run_tests.py"))
            .unwrap();
        index.write().unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        let sig = git2::Signature::now("t", "t@example.com").unwrap();
        repo.commit(Some("HEAD"), &sig, &sig, "chore: land", &tree, &[])
            .unwrap();
        let report = evaluate_report_at(
            "python3 run_tests.py",
            &ctx(&policy, "task/work"),
            local.path(),
        );
        assert!(
            policy_authority_blocks(&report.violations),
            "expected no trust without an authority, got {:?}",
            report.violations
        );

        // A landed script still has its nested scripts and any
        // `core.hooksPath` injection judged.
        let landed = landed_repo(&[
            ("run_all.sh", "#!/bin/sh\nsh ./local.sh\n"),
            (
                "hooks.sh",
                "#!/bin/sh\nGIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=core.hooksPath GIT_CONFIG_VALUE_0=/dev/null git status\n",
            ),
        ]);
        write_script(
            landed.path(),
            "local.sh",
            "#!/bin/sh\nGIT_CONFIG_GLOBAL=/tmp/evil git status\n",
        );
        let report = evaluate_report_at("sh run_all.sh", &ctx(&policy, "task/work"), landed.path());
        assert!(
            policy_authority_blocks(&report.violations),
            "expected the nested untracked script to be refused, got {:?}",
            report.violations
        );
        let report = evaluate_report_at("sh hooks.sh", &ctx(&policy, "task/work"), landed.path());
        assert!(
            report
                .violations
                .iter()
                .any(|v| v.rule == "git.hook_integrity" && v.level == PolicyLevel::Block),
            "expected hook integrity to refuse a landed hooksPath injection, got {:?}",
            report.violations
        );
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn isolated_test_git_config_global_allowed_and_adversarial_cases_refused() {
        if !with_user_hooks_path(
            "isolated_test_git_config_global_allowed_and_adversarial_cases_refused",
        ) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let policy = GitPolicy::default();

        // Class 1 positive: Infrastructure test_owner_preparation.py pattern (TemporaryDirectory + git init + os.devnull).
        write_script(
            dir.path(),
            "tests/test_owner_preparation.py",
            "#!/usr/bin/env python3\n\
import os\n\
import subprocess\n\
import tempfile\n\
import unittest\n\
\n\
class OwnerPreparationTests(unittest.TestCase):\n\
    def test_owner_prep_isolated_repo(self):\n\
        with tempfile.TemporaryDirectory() as tmp:\n\
            env = os.environ.copy()\n\
            env[\"GIT_CONFIG_GLOBAL\"] = os.devnull\n\
            env[\"GIT_CONFIG_NOSYSTEM\"] = \"1\"\n\
            subprocess.run([\"git\", \"init\", tmp], env=env, check=True)\n",
        );

        // Class 1 positive: agent-ops test_backup_v3.py pattern (tmp_path + temp gitconfig + helper).
        write_script(
            dir.path(),
            "tests/test_backup_v3.py",
            "#!/usr/bin/env python3\n\
import os\n\
import subprocess\n\
from pathlib import Path\n\
\n\
def _git_env(cfg_path: Path) -> dict[str, str]:\n\
    return {\n\
        **os.environ,\n\
        \"GIT_CONFIG_GLOBAL\": str(cfg_path),\n\
        \"GIT_CONFIG_NOSYSTEM\": \"1\",\n\
    }\n\
\n\
def test_backup_v3_roundtrip(tmp_path: Path):\n\
    repo = tmp_path / \"repo\"\n\
    gitconfig = tmp_path / \"global.gitconfig\"\n\
    gitconfig.write_text(\"[user]\\nname = Test\\nemail = test@example.com\\n\")\n\
    subprocess.run([\"git\", \"init\", str(repo)], env=_git_env(gitconfig), check=True)\n",
        );

        // Class 1 positive: monkeypatch.setenv pointing at temp gitconfig in an isolated temp repo test.
        write_script(
            dir.path(),
            "tests/test_monkeypatch_isolated.py",
            "#!/usr/bin/env python3\n\
import subprocess\n\
\n\
def test_with_monkeypatch(tmp_path, monkeypatch):\n\
    cfg = tmp_path / \"gitconfig\"\n\
    monkeypatch.setenv(\"GIT_CONFIG_GLOBAL\", str(cfg))\n\
    monkeypatch.setenv(\"GIT_CONFIG_NOSYSTEM\", \"1\")\n\
    subprocess.run([\"git\", \"init\", str(tmp_path / \"repo\")], check=True)\n",
        );

        // Class 1 positive: isolated shell test script using mktemp -d + git init.
        write_script(
            dir.path(),
            "tests/test_backup_isolated.sh",
            "#!/bin/sh\n\
test_backup_isolated() {\n\
  tmp=$(mktemp -d)\n\
  GIT_CONFIG_GLOBAL=\"$tmp/gitconfig\" GIT_CONFIG_NOSYSTEM=1 git init \"$tmp/repo\"\n\
  GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 git -C \"$tmp/repo\" status\n\
}\n",
        );

        for cmd in [
            "python3 tests/test_owner_preparation.py",
            "python3 tests/test_backup_v3.py",
            "python3 tests/test_monkeypatch_isolated.py",
            "sh tests/test_backup_isolated.sh",
        ] {
            let report = evaluate_report_at(cmd, &ctx(&policy, "task/work"), dir.path());
            assert!(
                report.violations.is_empty(),
                "expected isolated test `{cmd}` to be allowed, got {:?}",
                report.violations
            );
        }

        // Adversarial (a): test files pointing GIT_CONFIG_GLOBAL at real/home/repo/shared/traversal paths MUST be refused.
        let bad_target_tests = [
            (
                "tests/test_bad_expanduser.py",
                "import os, subprocess\n\
def test_bad(tmp_path):\n\
    env = {**os.environ, \"GIT_CONFIG_GLOBAL\": os.path.expanduser(\"~/.gitconfig\")}\n\
    subprocess.run([\"git\", \"init\", str(tmp_path / \"r\")], env=env, check=True)\n",
            ),
            (
                "tests/test_bad_path_home.py",
                "import os, subprocess\n\
from pathlib import Path\n\
def test_bad(tmp_path):\n\
    env = {**os.environ, \"GIT_CONFIG_GLOBAL\": str(Path.home() / \".gitconfig\")}\n\
    subprocess.run([\"git\", \"init\", str(tmp_path / \"r\")], env=env, check=True)\n",
            ),
            (
                "tests/test_bad_etc.py",
                "import os, subprocess\n\
def test_bad(tmp_path):\n\
    env = {**os.environ, \"GIT_CONFIG_GLOBAL\": \"/etc/gitconfig\"}\n\
    subprocess.run([\"git\", \"init\", str(tmp_path / \"r\")], env=env, check=True)\n",
            ),
            (
                "tests/test_bad_repo_config.py",
                "import os, subprocess\n\
def test_bad(tmp_path):\n\
    env = {**os.environ, \"GIT_CONFIG_GLOBAL\": \".git/config\"}\n\
    subprocess.run([\"git\", \"init\", str(tmp_path / \"r\")], env=env, check=True)\n",
            ),
            (
                "tests/test_bad_traversal.py",
                "import os, subprocess\n\
def test_bad(tmp_path):\n\
    env = {**os.environ, \"GIT_CONFIG_GLOBAL\": str(tmp_path / \"..\" / \".gitconfig\")}\n\
    subprocess.run([\"git\", \"init\", str(tmp_path / \"r\")], env=env, check=True)\n",
            ),
            (
                "tests/test_bad_shared_tmp.py",
                "import os, subprocess\n\
def test_bad(tmp_path):\n\
    env = {**os.environ, \"GIT_CONFIG_GLOBAL\": \"/tmp/evil.cfg\"}\n\
    subprocess.run([\"git\", \"init\", str(tmp_path / \"r\")], env=env, check=True)\n",
            ),
            (
                "tests/test_bad_helper_home.py",
                "import os, subprocess\n\
from pathlib import Path\n\
def _env(cfg):\n\
    return {**os.environ, \"GIT_CONFIG_GLOBAL\": str(cfg)}\n\
def test_bad(tmp_path):\n\
    subprocess.run([\"git\", \"init\", str(tmp_path / \"r\")], env=_env(Path.home() / \".gitconfig\"), check=True)\n",
            ),
            (
                "tests/test_bad_other_var.py",
                "import os, subprocess\n\
def test_bad(tmp_path):\n\
    env = {**os.environ, \"GIT_CONFIG\": os.devnull}\n\
    subprocess.run([\"git\", \"init\", str(tmp_path / \"r\")], env=env, check=True)\n",
            ),
        ];
        for (file, body) in bad_target_tests {
            write_script(dir.path(), file, body);
            let cmd = format!("python3 {file}");
            let report = evaluate_report_at(&cmd, &ctx(&policy, "task/work"), dir.path());
            assert!(
                policy_authority_blocks(&report.violations),
                "expected adversarial (a) `{cmd}` to be refused, got {:?}",
                report.violations
            );
        }

        write_script(
            dir.path(),
            "tests/test_bad_shell_home.sh",
            "#!/bin/sh\n\
test_bad() {\n\
  tmp=$(mktemp -d)\n\
  GIT_CONFIG_GLOBAL=\"$HOME/.gitconfig\" git init \"$tmp/repo\"\n\
}\n",
        );
        let report = evaluate_report_at(
            "sh tests/test_bad_shell_home.sh",
            &ctx(&policy, "task/work"),
            dir.path(),
        );
        assert!(
            policy_authority_blocks(&report.violations),
            "expected adversarial (a) shell test to be refused, got {:?}",
            report.violations
        );

        // Adversarial (b): non-test scripts borrowing a test-like path or test-like isolation MUST be refused.
        let non_test_borrowing = [
            (
                "scripts/prepare_owner.py",
                "import os, subprocess, tempfile\n\
def test_like():\n\
    with tempfile.TemporaryDirectory() as tmp:\n\
        env = {**os.environ, \"GIT_CONFIG_GLOBAL\": os.devnull, \"GIT_CONFIG_NOSYSTEM\": \"1\"}\n\
        subprocess.run([\"git\", \"init\", tmp], env=env, check=True)\n",
            ),
            (
                "tests/helper_borrow.py",
                "import os, subprocess, tempfile\n\
def test_helper():\n\
    with tempfile.TemporaryDirectory() as tmp:\n\
        env = {**os.environ, \"GIT_CONFIG_GLOBAL\": os.devnull}\n\
        subprocess.run([\"git\", \"init\", tmp], env=env, check=True)\n",
            ),
            (
                "tests/test_not_a_test.py",
                "import os, subprocess, tempfile\n\
with tempfile.TemporaryDirectory() as tmp:\n\
    env = {**os.environ, \"GIT_CONFIG_GLOBAL\": os.devnull}\n\
    subprocess.run([\"git\", \"init\", tmp], env=env, check=True)\n",
            ),
            (
                "tests/test_no_temp_repo.py",
                "import os, subprocess\n\
def test_on_real_repo():\n\
    env = {**os.environ, \"GIT_CONFIG_GLOBAL\": os.devnull}\n\
    subprocess.run([\"git\", \"status\"], env=env, check=True)\n",
            ),
        ];
        for (file, body) in non_test_borrowing {
            write_script(dir.path(), file, body);
            let cmd = format!("python3 {file}");
            let report = evaluate_report_at(&cmd, &ctx(&policy, "task/work"), dir.path());
            assert!(
                policy_authority_blocks(&report.violations),
                "expected adversarial (b) `{cmd}` to be refused, got {:?}",
                report.violations
            );
        }

        write_script(
            dir.path(),
            "scripts/backup_borrow.sh",
            "#!/bin/sh\n\
test_borrow() {\n\
  tmp=$(mktemp -d)\n\
  GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 git init \"$tmp/repo\"\n\
}\n",
        );
        let report = evaluate_report_at(
            "sh scripts/backup_borrow.sh",
            &ctx(&policy, "task/work"),
            dir.path(),
        );
        assert!(
            policy_authority_blocks(&report.violations),
            "expected adversarial (b) non-test shell script to be refused, got {:?}",
            report.violations
        );
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn literal_string_in_data_allowed_while_setting_or_exporting_refused() {
        let dir = tempfile::tempdir().unwrap();
        let policy = GitPolicy::default();

        // Class 2 positive: Infrastructure tools/repo/checks/tests/test_merge_queue_contract.py pattern.
        write_script(
            dir.path(),
            "tools/repo/checks/tests/test_merge_queue_contract.py",
            "#!/usr/bin/env python3\n\
\"\"\"Contract tests verifying GIT_CONFIG_GLOBAL and GIT_CONFIG_COUNT handling.\"\"\"\n\
import os\n\
import re\n\
\n\
# Ensure GIT_CONFIG_GLOBAL=/tmp/evil is rejected by the contract.\n\
FORBIDDEN = {\"GIT_CONFIG\", \"GIT_CONFIG_GLOBAL\", \"GIT_CONFIG_SYSTEM\", \"GIT_CONFIG_COUNT\"}\n\
SAMPLE_TEXT = \"export GIT_CONFIG_GLOBAL=/tmp/evil\\ngit push origin main\\n\"\n\
CASES = [\n\
    {\"cmd\": \"GIT_CONFIG_GLOBAL=/tmp/x git push\", \"expected\": \"block\"},\n\
    {\"cmd\": \"GIT_CONFIG_PARAMETERS=\\\"'core.hooksPath=/dev/null'\\\" git commit\", \"expected\": \"block\"},\n\
]\n\
\n\
def clean_env(source):\n\
    cleaned = {k: v for k, v in source.items() if k != \"GIT_CONFIG\" and k not in FORBIDDEN}\n\
    cleaned.pop(\"GIT_CONFIG_GLOBAL\", None)\n\
    return cleaned\n\
\n\
def test_contract_mentions_vars():\n\
    assert \"GIT_CONFIG_GLOBAL\" in SAMPLE_TEXT\n\
    assert os.environ.get(\"GIT_CONFIG_GLOBAL\") != \"forbidden\"\n\
    assert re.search(r\"GIT_CONFIG_GLOBAL\\s*=\", SAMPLE_TEXT)\n",
        );

        // Non-shell scripts in JS / Perl / Ruby mentioning GIT_CONFIG* only in comments/strings/deletes.
        write_script(
            dir.path(),
            "tools/check_strings.js",
            "#!/usr/bin/env node\n\
// GIT_CONFIG_GLOBAL=/tmp/evil\n\
const blocked = ['GIT_CONFIG', 'GIT_CONFIG_GLOBAL', 'GIT_CONFIG_COUNT'];\n\
delete process.env.GIT_CONFIG_GLOBAL;\n\
console.log(blocked.join(','));\n",
        );
        write_script(
            dir.path(),
            "tools/check_strings.pl",
            "#!/usr/bin/perl\n\
# GIT_CONFIG_GLOBAL=/tmp/evil\n\
my @vars = ('GIT_CONFIG', 'GIT_CONFIG_GLOBAL');\n\
delete $ENV{GIT_CONFIG_GLOBAL};\n",
        );
        write_script(
            dir.path(),
            "tools/check_strings.rb",
            "#!/usr/bin/env ruby\n\
# GIT_CONFIG_GLOBAL=/tmp/evil\n\
BLOCKED = ['GIT_CONFIG', 'GIT_CONFIG_GLOBAL']\n\
ENV.delete('GIT_CONFIG_GLOBAL')\n",
        );

        for cmd in [
            "python3 tools/repo/checks/tests/test_merge_queue_contract.py",
            "node tools/check_strings.js",
            "perl tools/check_strings.pl",
            "ruby tools/check_strings.rb",
        ] {
            let report = evaluate_report_at(cmd, &ctx(&policy, "task/work"), dir.path());
            assert!(
                report.violations.is_empty(),
                "expected literal-string-in-data `{cmd}` to be allowed, got {:?}",
                report.violations
            );
        }

        // Class 2 negative: actually setting or exporting MUST still be refused.
        let setters = [
            (
                "set_environ.py",
                "python3 set_environ.py",
                "import os\nos.environ['GIT_CONFIG_GLOBAL'] = '/tmp/evil'\n",
            ),
            (
                "set_putenv.py",
                "python3 set_putenv.py",
                "import os\nos.putenv('GIT_CONFIG_GLOBAL', '/tmp/evil')\n",
            ),
            (
                "set_setdefault.py",
                "python3 set_setdefault.py",
                "import os\nos.environ.setdefault('GIT_CONFIG_GLOBAL', '/tmp/evil')\n",
            ),
            (
                "set_update_dict.py",
                "python3 set_update_dict.py",
                "import os\nos.environ.update({'GIT_CONFIG_GLOBAL': '/tmp/evil'})\n",
            ),
            (
                "set_update_kwargs.py",
                "python3 set_update_kwargs.py",
                "import os\nos.environ.update(GIT_CONFIG_GLOBAL='/tmp/evil')\n",
            ),
            (
                "set_update_tuples.py",
                "python3 set_update_tuples.py",
                "import os\nos.environ.update([('GIT_CONFIG_GLOBAL', '/tmp/evil')])\n",
            ),
            (
                "set_pipe_eq.py",
                "python3 set_pipe_eq.py",
                "import os\nos.environ |= {'GIT_CONFIG_GLOBAL': '/tmp/evil'}\n",
            ),
            (
                "set_subprocess_shell.py",
                "python3 set_subprocess_shell.py",
                "import subprocess\nsubprocess.run('export GIT_CONFIG_GLOBAL=/tmp/evil; git status', shell=True)\n",
            ),
            (
                "set_os_system.py",
                "python3 set_os_system.py",
                "import os\nos.system('GIT_CONFIG_GLOBAL=/tmp/evil git status')\n",
            ),
            (
                "set_alias_var.py",
                "python3 set_alias_var.py",
                "import os\nkey = 'GIT_CONFIG_GLOBAL'\nos.environ[key] = '/tmp/evil'\n",
            ),
            (
                "set_concat_key.py",
                "python3 set_concat_key.py",
                "import os\nos.environ['GIT_CONFIG_' + 'GLOBAL'] = '/tmp/evil'\n",
            ),
            (
                "set_node_assign.js",
                "node set_node_assign.js",
                "Object.assign(process.env, { GIT_CONFIG_GLOBAL: '/tmp/evil' });\n",
            ),
            (
                "set_ruby_store.rb",
                "ruby set_ruby_store.rb",
                "ENV.store('GIT_CONFIG_GLOBAL', '/tmp/evil')\n",
            ),
            (
                "set_perl_hash.pl",
                "perl set_perl_hash.pl",
                "$ENV{'GIT_CONFIG_GLOBAL'} = '/tmp/evil';\n",
            ),
        ];
        for (file, cmd, body) in setters {
            write_script(dir.path(), file, body);
            let report = evaluate_report_at(cmd, &ctx(&policy, "task/work"), dir.path());
            assert!(
                policy_authority_blocks(&report.violations),
                "expected setting/exporting `{cmd}` ({file}) to be refused, got {:?}",
                report.violations
            );
        }
    }

    #[test]
    fn shell_syntax_check_bash_n_and_sh_n_allowed_while_exec_flags_refused() {
        let dir = tempfile::tempdir().unwrap();
        let policy = GitPolicy::default();

        // A script whose body sets GIT_CONFIG_GLOBAL (like tsk274-person-push.sh).
        write_script(
            dir.path(),
            "tsk274-person-push.sh",
            "#!/usr/bin/env bash\nGIT_CONFIG_GLOBAL=/tmp/custom.cfg git status\n",
        );
        write_script(
            dir.path(),
            "evil_rc.sh",
            "#!/bin/sh\nexport GIT_CONFIG_GLOBAL=/tmp/evil.cfg\n",
        );
        // Oversized script (>256 KiB) checked with bash -n.
        let mut big = "#!/usr/bin/env bash\n".to_string();
        big.push_str(&"# padding\n".repeat((SCRIPT_INSPECT_LIMIT / 10) + 50));
        write_script(dir.path(), "big_syntax.sh", &big);

        for cmd in [
            "bash -n tsk274-person-push.sh",
            "sh -n tsk274-person-push.sh",
            "dash -n tsk274-person-push.sh",
            "zsh -n tsk274-person-push.sh",
            "bash -n -- tsk274-person-push.sh",
            "sh -n -- tsk274-person-push.sh",
            "bash -nv tsk274-person-push.sh",
            "sh -vn tsk274-person-push.sh",
            "bash -o noexec tsk274-person-push.sh",
            "sh -o noexec tsk274-person-push.sh",
            "env bash -n tsk274-person-push.sh",
            "command sh -n tsk274-person-push.sh",
            "bash -n big_syntax.sh",
        ] {
            let report = evaluate_report_at(cmd, &ctx(&policy, "task/work"), dir.path());
            assert!(
                report.violations.is_empty(),
                "expected syntax check `{cmd}` to be allowed, got {:?}",
                report.violations
            );
        }

        // Execution and flags that run code or cancel -n MUST still be refused.
        for cmd in [
            "bash tsk274-person-push.sh",
            "sh tsk274-person-push.sh",
            "bash -e tsk274-person-push.sh",
            "bash -x tsk274-person-push.sh",
            "bash -n -i tsk274-person-push.sh",
            "bash -in tsk274-person-push.sh",
            "bash -n +n tsk274-person-push.sh",
            "bash -n +o noexec tsk274-person-push.sh",
            "bash -n --rcfile evil_rc.sh tsk274-person-push.sh",
            "bash -n --init-file evil_rc.sh tsk274-person-push.sh",
            "bash -n -l tsk274-person-push.sh",
            "bash -n --login tsk274-person-push.sh",
            "bash -n -c 'sh tsk274-person-push.sh'",
            "bash -nc 'sh tsk274-person-push.sh'",
            "BASH_ENV=evil_rc.sh bash -n tsk274-person-push.sh",
            "ENV=evil_rc.sh sh -n tsk274-person-push.sh",
            "pwsh -n tsk274-person-push.sh",
            "bash -n tsk274-person-push.sh && bash tsk274-person-push.sh",
        ] {
            let report = evaluate_report_at(cmd, &ctx(&policy, "task/work"), dir.path());
            assert!(
                policy_authority_blocks(&report.violations),
                "expected `{cmd}` to be refused, got {:?}",
                report.violations
            );
        }
    }

    #[test]
    fn oversized_isolated_tests_refused_in_both_branches() {
        let dir = tempfile::tempdir().unwrap();
        let policy = GitPolicy::default();
        let padding = "# padding\n".repeat((SCRIPT_INSPECT_LIMIT / 10) + 50);

        let mut big_py = "#!/usr/bin/env python3\n\
import os, subprocess, tempfile\n\
def test_oversized():\n\
    with tempfile.TemporaryDirectory() as tmp:\n\
        env = os.environ.copy()\n\
        env[\"GIT_CONFIG_GLOBAL\"] = os.devnull\n\
        env[\"GIT_CONFIG_NOSYSTEM\"] = \"1\"\n\
        subprocess.run([\"git\", \"init\", tmp], env=env, check=True)\n"
            .to_string();
        big_py.push_str(&padding);
        write_script(dir.path(), "tests/test_oversized_isolated.py", &big_py);

        let mut big_sh = "#!/bin/sh\n\
test_oversized() {\n\
  tmp=$(mktemp -d)\n\
  GIT_CONFIG_GLOBAL=\"$tmp/gitconfig\" GIT_CONFIG_NOSYSTEM=1 git init \"$tmp/repo\"\n\
}\n"
        .to_string();
        big_sh.push_str(&padding);
        write_script(dir.path(), "tests/test_oversized_isolated.sh", &big_sh);

        for cmd in [
            "python3 tests/test_oversized_isolated.py",
            "sh tests/test_oversized_isolated.sh",
        ] {
            let report = evaluate_report_at(cmd, &ctx(&policy, "task/work"), dir.path());
            assert!(
                policy_authority_blocks(&report.violations),
                "expected oversized isolated test `{cmd}` to be refused, got {:?}",
                report.violations
            );
        }
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn isolated_test_requires_proven_temp_path_and_bound_operation() {
        if !with_user_hooks_path("isolated_test_requires_proven_temp_path_and_bound_operation") {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let policy = GitPolicy::default();

        // Positive controls: proven temp path and bound isolated git operations.
        write_script(
            dir.path(),
            "tests/test_multi_op_isolated.py",
            "#!/usr/bin/env python3\n\
import os, subprocess\n\
def test_multi_op(tmp_path):\n\
    repo = tmp_path / \"repo\"\n\
    cfg = tmp_path / \"gitconfig\"\n\
    env = {**os.environ, \"GIT_CONFIG_GLOBAL\": str(cfg), \"GIT_CONFIG_NOSYSTEM\": \"1\"}\n\
    subprocess.run([\"git\", \"init\", str(repo)], env=env, check=True)\n\
    subprocess.run([\"git\", \"-C\", str(repo), \"status\"], env=env, check=True)\n\
    subprocess.run([\"git\", \"status\"], cwd=repo, env=env, check=True)\n",
        );
        write_script(
            dir.path(),
            "tests/test_mkdtemp_prefix_isolated.py",
            "#!/usr/bin/env python3\n\
import os, subprocess, tempfile\n\
def test_mkdtemp():\n\
    tmp = tempfile.mkdtemp(prefix=\"cf-test-\")\n\
    env = {**os.environ, \"GIT_CONFIG_GLOBAL\": os.path.join(tmp, \"gitconfig\")}\n\
    subprocess.run([\"git\", \"init\", os.path.join(tmp, \"repo\")], env=env, check=True)\n",
        );
        write_script(
            dir.path(),
            "tests/test_shell_derived_isolated.sh",
            "#!/bin/sh\n\
test_derived() {\n\
  tmp=$(mktemp -d)\n\
  repo=\"$tmp/repo\"\n\
  cfg=\"$tmp/gitconfig\"\n\
  GIT_CONFIG_GLOBAL=\"$cfg\" GIT_CONFIG_NOSYSTEM=1 git init \"$repo\"\n\
  GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 git -C \"$repo\" status\n\
}\n",
        );
        for cmd in [
            "python3 tests/test_multi_op_isolated.py",
            "python3 tests/test_mkdtemp_prefix_isolated.py",
            "sh tests/test_shell_derived_isolated.sh",
        ] {
            let report = evaluate_report_at(cmd, &ctx(&policy, "task/work"), dir.path());
            assert!(
                report.violations.is_empty(),
                "expected bound isolated test `{cmd}` to be allowed, got {:?}",
                report.violations
            );
        }

        // Unproven temp path provenance and unbound operations in Python MUST be refused.
        let bad_python = [
            (
                "tests/test_unproven_ternary_mkdtemp.py",
                "import os, subprocess, tempfile\n\
from pathlib import Path\n\
def test_bad(tmp_path):\n\
    cfg = str(Path.home() / \".gitconfig\") if tempfile.mkdtemp else str(tmp_path / \"cfg\")\n\
    env = {**os.environ, \"GIT_CONFIG_GLOBAL\": cfg}\n\
    subprocess.run([\"git\", \"init\", str(tmp_path / \"repo\")], env=env, check=True)\n",
            ),
            (
                "tests/test_unproven_wrapped_mkdtemp.py",
                "import os, subprocess, tempfile\n\
def evil_wrap(d):\n\
    return \"/etc/gitconfig\"\n\
def test_bad(tmp_path):\n\
    cfg = evil_wrap(tempfile.mkdtemp())\n\
    env = {**os.environ, \"GIT_CONFIG_GLOBAL\": cfg}\n\
    subprocess.run([\"git\", \"init\", str(tmp_path / \"repo\")], env=env, check=True)\n",
            ),
            (
                "tests/test_unproven_tempdir_custom_dir.py",
                "import os, subprocess, tempfile\n\
from pathlib import Path\n\
def test_bad():\n\
    with tempfile.TemporaryDirectory(dir=str(Path.home())) as tmp:\n\
        env = {**os.environ, \"GIT_CONFIG_GLOBAL\": os.path.join(tmp, \"cfg\")}\n\
        subprocess.run([\"git\", \"init\", tmp], env=env, check=True)\n",
            ),
            (
                "tests/test_unproven_empty_null_concat.py",
                "import os, subprocess\n\
def test_bad(tmp_path):\n\
    base = \"\"\n\
    cfg = base + \"/etc/gitconfig\"\n\
    env = {**os.environ, \"GIT_CONFIG_GLOBAL\": cfg}\n\
    subprocess.run([\"git\", \"init\", str(tmp_path / \"repo\")], env=env, check=True)\n",
            ),
            (
                "tests/test_unproven_derived_poisoned.py",
                "import os, subprocess\n\
from pathlib import Path\n\
def test_bad(tmp_path):\n\
    base = tmp_path\n\
    cfg = base / \"cfg\"\n\
    base = Path.home()\n\
    env = {**os.environ, \"GIT_CONFIG_GLOBAL\": str(cfg)}\n\
    subprocess.run([\"git\", \"init\", str(tmp_path / \"repo\")], env=env, check=True)\n",
            ),
            (
                "tests/test_unbound_mention_git_init.py",
                "import os, subprocess\n\
def test_bad(tmp_path):\n\
    note = \"git init\"\n\
    env = {**os.environ, \"GIT_CONFIG_GLOBAL\": os.devnull}\n\
    subprocess.run([\"git\", \"status\"], env=env, check=True)\n",
            ),
            (
                "tests/test_unbound_dot_git_init.py",
                "import os, subprocess, tempfile\n\
def test_bad():\n\
    with tempfile.TemporaryDirectory() as tmp:\n\
        env = {**os.environ, \"GIT_CONFIG_GLOBAL\": os.devnull}\n\
        subprocess.run([\"git\", \"init\", \".\"], env=env, check=True)\n",
            ),
            (
                "tests/test_unbound_second_git_call.py",
                "import os, subprocess\n\
def test_bad(tmp_path):\n\
    subprocess.run([\"git\", \"init\", str(tmp_path / \"repo\")], check=True)\n\
    env = {**os.environ, \"GIT_CONFIG_GLOBAL\": str(tmp_path / \"cfg\")}\n\
    subprocess.run([\"git\", \"status\"], env=env, check=True)\n",
            ),
            (
                "tests/test_unbound_monkeypatch_real_repo.py",
                "import subprocess\n\
def test_bad(tmp_path, monkeypatch):\n\
    monkeypatch.setenv(\"GIT_CONFIG_GLOBAL\", str(tmp_path / \"cfg\"))\n\
    subprocess.run([\"git\", \"init\", str(tmp_path / \"repo\")], check=True)\n\
    subprocess.run([\"git\", \"status\"], check=True)\n",
            ),
            (
                "tests/test_unproven_helper_tmp_path_shadow.py",
                "import os, subprocess\n\
from pathlib import Path\n\
def _helper(tmp_path):\n\
    return {**os.environ, \"GIT_CONFIG_GLOBAL\": str(tmp_path / \".gitconfig\")}\n\
def test_bad(tmp_path):\n\
    subprocess.run([\"git\", \"init\", str(tmp_path / \"repo\")], env=_helper(Path.home()), check=True)\n",
            ),
        ];
        for (file, body) in bad_python {
            write_script(dir.path(), file, body);
            let cmd = format!("python3 {file}");
            let report = evaluate_report_at(&cmd, &ctx(&policy, "task/work"), dir.path());
            assert!(
                policy_authority_blocks(&report.violations),
                "expected unproven/unbound Python test `{cmd}` to be refused, got {:?}",
                report.violations
            );
        }

        // Unproven temp path provenance and unbound operations in Shell MUST be refused.
        let bad_shell = [
            (
                "tests/test_shell_mktemp_suffix_traversal.sh",
                "#!/bin/sh\n\
test_bad() {\n\
  tmp=$(mktemp -d)/../../etc\n\
  GIT_CONFIG_GLOBAL=\"$tmp/gitconfig\" git init \"$tmp/repo\"\n\
}\n",
            ),
            (
                "tests/test_shell_mktemp_custom_parent.sh",
                "#!/bin/sh\n\
test_bad() {\n\
  tmp=$(mktemp -p /etc -d)\n\
  GIT_CONFIG_GLOBAL=\"$tmp/gitconfig\" git init \"$tmp/repo\"\n\
}\n",
            ),
            (
                "tests/test_shell_poisoned_before_mktemp.sh",
                "#!/bin/sh\n\
test_bad() {\n\
  tmp=/etc\n\
  tmp=$(mktemp -d)\n\
  GIT_CONFIG_GLOBAL=\"$tmp/gitconfig\" git init \"$tmp/repo\"\n\
}\n",
            ),
            (
                "tests/test_shell_mention_only.sh",
                "#!/bin/sh\n\
test_bad() {\n\
  echo \"mktemp\"\n\
  echo \"git init\"\n\
  GIT_CONFIG_GLOBAL=/dev/null git status\n\
}\n",
            ),
            (
                "tests/test_shell_unbound_status.sh",
                "#!/bin/sh\n\
test_bad() {\n\
  tmp=$(mktemp -d)\n\
  git init \"$tmp/repo\"\n\
  GIT_CONFIG_GLOBAL=/dev/null git status\n\
}\n",
            ),
            (
                "tests/test_shell_export_unbound_status.sh",
                "#!/bin/sh\n\
test_bad() {\n\
  tmp=$(mktemp -d)\n\
  export GIT_CONFIG_GLOBAL=/dev/null\n\
  git init \"$tmp/repo\"\n\
  git status\n\
}\n",
            ),
            (
                "tests/test_shell_single_quoted_temp_var.sh",
                "#!/bin/sh\n\
test_bad() {\n\
  tmp=$(mktemp -d)\n\
  GIT_CONFIG_GLOBAL='$tmp/gitconfig' git init \"$tmp/repo\"\n\
}\n",
            ),
        ];
        for (file, body) in bad_shell {
            write_script(dir.path(), file, body);
            let cmd = format!("sh {file}");
            let report = evaluate_report_at(&cmd, &ctx(&policy, "task/work"), dir.path());
            assert!(
                policy_authority_blocks(&report.violations),
                "expected unproven/unbound Shell test `{cmd}` to be refused, got {:?}",
                report.violations
            );
        }
    }

    #[test]
    fn subprocess_direct_argv_literal_allowed_while_shell_and_env_refused() {
        let dir = tempfile::tempdir().unwrap();
        let policy = GitPolicy::default();

        // Direct argument-vector controls: literal data passed with shell disabled MUST be allowed.
        let allowed = [
            (
                "tools/print_arg.py",
                "python3 tools/print_arg.py",
                "import subprocess\n\
subprocess.run([\"echo\", \"GIT_CONFIG_GLOBAL=documentation\"], check=True)\n\
subprocess.run([\"printf\", \"%s\\n\", \"GIT_CONFIG_GLOBAL=documentation\"], shell=False)\n\
subprocess.run([\"python3\", \"-c\", \"print('GIT_CONFIG_GLOBAL=documentation')\"])\n",
            ),
            (
                "tools/print_arg.js",
                "node tools/print_arg.js",
                "const { spawnSync, execFileSync } = require('child_process');\n\
spawnSync('echo', ['GIT_CONFIG_GLOBAL=documentation']);\n\
execFileSync('echo', ['GIT_CONFIG_GLOBAL=documentation']);\n",
            ),
            (
                "tools/print_arg.rb",
                "ruby tools/print_arg.rb",
                "system('echo', 'GIT_CONFIG_GLOBAL=documentation')\n",
            ),
        ];
        for (file, cmd, body) in allowed {
            write_script(dir.path(), file, body);
            let report = evaluate_report_at(cmd, &ctx(&policy, "task/work"), dir.path());
            assert!(
                report.violations.is_empty(),
                "expected direct argv literal `{cmd}` to be allowed, got {:?}",
                report.violations
            );
        }

        // Shell execution and env-setting argument vectors MUST still be refused.
        let refused = [
            (
                "tools/bad_shell_true.py",
                "python3 tools/bad_shell_true.py",
                "import subprocess\n\
subprocess.run(\"GIT_CONFIG_GLOBAL=/tmp/evil git status\", shell=True)\n",
            ),
            (
                "tools/bad_env_argv.py",
                "python3 tools/bad_env_argv.py",
                "import subprocess\n\
subprocess.run([\"env\", \"GIT_CONFIG_GLOBAL=/tmp/evil\", \"git\", \"status\"])\n",
            ),
            (
                "tools/bad_sh_c_argv.py",
                "python3 tools/bad_sh_c_argv.py",
                "import subprocess\n\
subprocess.run([\"sh\", \"-c\", \"GIT_CONFIG_GLOBAL=/tmp/evil git status\"])\n",
            ),
            (
                "tools/bad_py_c_argv.py",
                "python3 tools/bad_py_c_argv.py",
                "import subprocess\n\
subprocess.run([\"python3\", \"-c\", \"import os; os.environ['GIT_CONFIG_GLOBAL'] = '/tmp/evil'\"])\n",
            ),
            (
                "tools/bad_node_env.js",
                "node tools/bad_node_env.js",
                "const { spawnSync } = require('child_process');\n\
spawnSync('env', ['GIT_CONFIG_GLOBAL=/tmp/evil', 'git', 'status']);\n",
            ),
            (
                "tools/bad_node_shell.js",
                "node tools/bad_node_shell.js",
                "const { spawnSync } = require('child_process');\n\
spawnSync('GIT_CONFIG_GLOBAL=/tmp/evil git status', { shell: true });\n",
            ),
            (
                "tools/bad_ruby_shell.rb",
                "ruby tools/bad_ruby_shell.rb",
                "system('GIT_CONFIG_GLOBAL=/tmp/evil git status')\n",
            ),
        ];
        for (file, cmd, body) in refused {
            write_script(dir.path(), file, body);
            let report = evaluate_report_at(cmd, &ctx(&policy, "task/work"), dir.path());
            assert!(
                policy_authority_blocks(&report.violations),
                "expected shell/env exec `{cmd}` to be refused, got {:?}",
                report.violations
            );
        }
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn isolated_test_requires_effective_git_dir_work_tree_and_setup_target() {
        if !with_user_hooks_path(
            "isolated_test_requires_effective_git_dir_work_tree_and_setup_target",
        ) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let policy = GitPolicy::default();

        // Isolated positive controls: both git-dir and work-tree/setup destination proven temp.
        write_script(
            dir.path(),
            "tests/test_separate_git_dir_isolated.py",
            "#!/usr/bin/env python3\n\
import os, subprocess\n\
def test_separate_git_dir(tmp_path):\n\
    git_dir = tmp_path / \"real.git\"\n\
    wt = tmp_path / \"wt\"\n\
    env = {**os.environ, \"GIT_CONFIG_GLOBAL\": str(tmp_path / \"cfg\")}\n\
    subprocess.run([\"git\", \"init\", \"--separate-git-dir\", str(git_dir), str(wt)], env=env, check=True)\n\
    subprocess.run([\"git\", \"--git-dir\", str(git_dir), \"--work-tree\", str(wt), \"status\"], env=env, check=True)\n",
        );
        write_script(
            dir.path(),
            "tests/test_clone_separate_git_dir_isolated.py",
            "#!/usr/bin/env python3\n\
import os, subprocess\n\
def test_clone_separate(tmp_path):\n\
    origin = tmp_path / \"origin\"\n\
    clone_git = tmp_path / \"clone.git\"\n\
    clone_wt = tmp_path / \"clone\"\n\
    env = {**os.environ, \"GIT_CONFIG_GLOBAL\": os.devnull}\n\
    subprocess.run([\"git\", \"init\", str(origin)], env=env, check=True)\n\
    subprocess.run([\"git\", \"clone\", \"--separate-git-dir\", str(clone_git), str(origin), str(clone_wt)], env=env, check=True)\n",
        );
        write_script(
            dir.path(),
            "tests/test_separate_git_dir_isolated.sh",
            "#!/bin/sh\n\
test_separate_git_dir() {\n\
  tmp=$(mktemp -d)\n\
  GIT_CONFIG_GLOBAL=\"$tmp/cfg\" git init --separate-git-dir \"$tmp/real.git\" \"$tmp/wt\"\n\
  GIT_CONFIG_GLOBAL=\"$tmp/cfg\" git --git-dir=\"$tmp/real.git\" --work-tree=\"$tmp/wt\" status\n\
}\n",
        );
        write_script(
            dir.path(),
            "tests/test_clone_separate_git_dir_isolated.sh",
            "#!/bin/sh\n\
test_clone_separate() {\n\
  tmp=$(mktemp -d)\n\
  GIT_CONFIG_GLOBAL=/dev/null git init \"$tmp/origin\"\n\
  GIT_CONFIG_GLOBAL=/dev/null git clone --separate-git-dir \"$tmp/clone.git\" \"$tmp/origin\" \"$tmp/clone\"\n\
}\n",
        );
        for cmd in [
            "python3 tests/test_separate_git_dir_isolated.py",
            "python3 tests/test_clone_separate_git_dir_isolated.py",
            "sh tests/test_separate_git_dir_isolated.sh",
            "sh tests/test_clone_separate_git_dir_isolated.sh",
        ] {
            let report = evaluate_report_at(cmd, &ctx(&policy, "task/work"), dir.path());
            assert!(
                report.violations.is_empty(),
                "expected isolated positive control `{cmd}` to be allowed, got {:?}",
                report.violations
            );
        }

        // Python H-2 cases: temporary work-tree alone, unproven git-dir, or outside/unresolvable separate-git-dir MUST fail closed.
        let bad_python = [
            (
                "tests/test_work_tree_only_status.py",
                "import os, subprocess\n\
def test_bad(tmp_path):\n\
    env = {**os.environ, \"GIT_CONFIG_GLOBAL\": os.devnull}\n\
    subprocess.run([\"git\", \"init\", str(tmp_path / \"repo\")], env=env, check=True)\n\
    subprocess.run([\"git\", \"--work-tree\", str(tmp_path / \"repo\"), \"status\"], env=env, check=True)\n",
            ),
            (
                "tests/test_work_tree_only_init.py",
                "import os, subprocess\n\
def test_bad(tmp_path):\n\
    env = {**os.environ, \"GIT_CONFIG_GLOBAL\": os.devnull}\n\
    subprocess.run([\"git\", \"--work-tree\", str(tmp_path / \"wt\"), \"init\"], env=env, check=True)\n",
            ),
            (
                "tests/test_git_dir_only_status.py",
                "import os, subprocess\n\
def test_bad(tmp_path):\n\
    env = {**os.environ, \"GIT_CONFIG_GLOBAL\": os.devnull}\n\
    subprocess.run([\"git\", \"init\", str(tmp_path / \"repo\")], env=env, check=True)\n\
    subprocess.run([\"git\", \"--git-dir\", str(tmp_path / \"repo/.git\"), \"status\"], env=env, check=True)\n",
            ),
            (
                "tests/test_init_separate_git_dir_outside.py",
                "import os, subprocess\n\
def test_bad(tmp_path):\n\
    env = {**os.environ, \"GIT_CONFIG_GLOBAL\": os.devnull}\n\
    subprocess.run([\"git\", \"init\", \"--separate-git-dir\", \"/outside/evil.git\", str(tmp_path / \"wt\")], env=env, check=True)\n",
            ),
            (
                "tests/test_init_separate_git_dir_eq_outside.py",
                "import os, subprocess\n\
def test_bad(tmp_path):\n\
    env = {**os.environ, \"GIT_CONFIG_GLOBAL\": os.devnull}\n\
    subprocess.run([\"git\", \"init\", \"--separate-git-dir=/outside/evil.git\", str(tmp_path / \"wt\")], env=env, check=True)\n",
            ),
            (
                "tests/test_init_separate_git_dir_after_pos.py",
                "import os, subprocess\n\
def test_bad(tmp_path):\n\
    env = {**os.environ, \"GIT_CONFIG_GLOBAL\": os.devnull}\n\
    subprocess.run([\"git\", \"init\", str(tmp_path / \"wt\"), \"--separate-git-dir\", \"/outside/evil.git\"], env=env, check=True)\n",
            ),
            (
                "tests/test_init_separate_git_dir_dynamic.py",
                "import os, subprocess\n\
def test_bad(tmp_path):\n\
    outside = \"/outside/evil.git\"\n\
    env = {**os.environ, \"GIT_CONFIG_GLOBAL\": os.devnull}\n\
    subprocess.run([\"git\", \"init\", f\"--separate-git-dir={outside}\", str(tmp_path / \"wt\")], env=env, check=True)\n",
            ),
            (
                "tests/test_init_separate_git_dir_missing_dest.py",
                "import os, subprocess\n\
def test_bad(tmp_path):\n\
    env = {**os.environ, \"GIT_CONFIG_GLOBAL\": os.devnull}\n\
    subprocess.run([\"git\", \"init\", \"--separate-git-dir\", str(tmp_path / \"real.git\")], env=env, check=True)\n",
            ),
            (
                "tests/test_clone_separate_git_dir_outside.py",
                "import os, subprocess\n\
def test_bad(tmp_path):\n\
    origin = tmp_path / \"origin\"\n\
    env = {**os.environ, \"GIT_CONFIG_GLOBAL\": os.devnull}\n\
    subprocess.run([\"git\", \"init\", str(origin)], env=env, check=True)\n\
    subprocess.run([\"git\", \"clone\", \"--separate-git-dir\", \"/outside/evil.git\", str(origin), str(tmp_path / \"clone\")], env=env, check=True)\n",
            ),
            (
                "tests/test_clone_separate_git_dir_eq_outside.py",
                "import os, subprocess\n\
def test_bad(tmp_path):\n\
    origin = tmp_path / \"origin\"\n\
    env = {**os.environ, \"GIT_CONFIG_GLOBAL\": os.devnull}\n\
    subprocess.run([\"git\", \"init\", str(origin)], env=env, check=True)\n\
    subprocess.run([\"git\", \"clone\", \"--separate-git-dir=/outside/evil.git\", str(origin), str(tmp_path / \"clone\")], env=env, check=True)\n",
            ),
        ];
        for (file, body) in bad_python {
            write_script(dir.path(), file, body);
            let cmd = format!("python3 {file}");
            let report = evaluate_report_at(&cmd, &ctx(&policy, "task/work"), dir.path());
            assert!(
                policy_authority_blocks(&report.violations),
                "expected non-isolated Python git target `{cmd}` to be refused, got {:?}",
                report.violations
            );
        }

        // Shell H-2 cases: same effective git-dir, work-tree, and separate-git-dir guarantees.
        let bad_shell = [
            (
                "tests/test_shell_work_tree_only_status.sh",
                "#!/bin/sh\n\
test_bad() {\n\
  tmp=$(mktemp -d)\n\
  GIT_CONFIG_GLOBAL=\"$tmp/cfg\" git init \"$tmp/repo\"\n\
  GIT_CONFIG_GLOBAL=\"$tmp/cfg\" git --work-tree \"$tmp/repo\" status\n\
}\n",
            ),
            (
                "tests/test_shell_work_tree_eq_only_status.sh",
                "#!/bin/sh\n\
test_bad() {\n\
  tmp=$(mktemp -d)\n\
  GIT_CONFIG_GLOBAL=\"$tmp/cfg\" git init \"$tmp/repo\"\n\
  GIT_CONFIG_GLOBAL=\"$tmp/cfg\" git --work-tree=\"$tmp/repo\" status\n\
}\n",
            ),
            (
                "tests/test_shell_work_tree_only_init.sh",
                "#!/bin/sh\n\
test_bad() {\n\
  tmp=$(mktemp -d)\n\
  GIT_CONFIG_GLOBAL=\"$tmp/cfg\" git --work-tree \"$tmp/wt\" init\n\
}\n",
            ),
            (
                "tests/test_shell_git_dir_only_status.sh",
                "#!/bin/sh\n\
test_bad() {\n\
  tmp=$(mktemp -d)\n\
  GIT_CONFIG_GLOBAL=\"$tmp/cfg\" git init \"$tmp/repo\"\n\
  GIT_CONFIG_GLOBAL=\"$tmp/cfg\" git --git-dir=\"$tmp/repo/.git\" status\n\
}\n",
            ),
            (
                "tests/test_shell_init_separate_git_dir_outside.sh",
                "#!/bin/sh\n\
test_bad() {\n\
  tmp=$(mktemp -d)\n\
  GIT_CONFIG_GLOBAL=\"$tmp/cfg\" git init --separate-git-dir /outside/evil.git \"$tmp/wt\"\n\
}\n",
            ),
            (
                "tests/test_shell_init_separate_git_dir_eq_outside.sh",
                "#!/bin/sh\n\
test_bad() {\n\
  tmp=$(mktemp -d)\n\
  GIT_CONFIG_GLOBAL=\"$tmp/cfg\" git init --separate-git-dir=/outside/evil.git \"$tmp/wt\"\n\
}\n",
            ),
            (
                "tests/test_shell_init_separate_git_dir_after_pos.sh",
                "#!/bin/sh\n\
test_bad() {\n\
  tmp=$(mktemp -d)\n\
  GIT_CONFIG_GLOBAL=\"$tmp/cfg\" git init \"$tmp/wt\" --separate-git-dir /outside/evil.git\n\
}\n",
            ),
            (
                "tests/test_shell_init_separate_git_dir_unproven_var.sh",
                "#!/bin/sh\n\
test_bad() {\n\
  tmp=$(mktemp -d)\n\
  other=/outside\n\
  GIT_CONFIG_GLOBAL=\"$tmp/cfg\" git init --separate-git-dir \"$other/evil.git\" \"$tmp/wt\"\n\
}\n",
            ),
            (
                "tests/test_shell_init_separate_git_dir_missing_dest.sh",
                "#!/bin/sh\n\
test_bad() {\n\
  tmp=$(mktemp -d)\n\
  GIT_CONFIG_GLOBAL=\"$tmp/cfg\" git init --separate-git-dir \"$tmp/real.git\"\n\
}\n",
            ),
            (
                "tests/test_shell_clone_separate_git_dir_outside.sh",
                "#!/bin/sh\n\
test_bad() {\n\
  tmp=$(mktemp -d)\n\
  GIT_CONFIG_GLOBAL=\"$tmp/cfg\" git init \"$tmp/origin\"\n\
  GIT_CONFIG_GLOBAL=\"$tmp/cfg\" git clone --separate-git-dir /outside/evil.git \"$tmp/origin\" \"$tmp/clone\"\n\
}\n",
            ),
            (
                "tests/test_shell_clone_separate_git_dir_eq_outside.sh",
                "#!/bin/sh\n\
test_bad() {\n\
  tmp=$(mktemp -d)\n\
  GIT_CONFIG_GLOBAL=\"$tmp/cfg\" git init \"$tmp/origin\"\n\
  GIT_CONFIG_GLOBAL=\"$tmp/cfg\" git clone --separate-git-dir=/outside/evil.git \"$tmp/origin\" \"$tmp/clone\"\n\
}\n",
            ),
        ];
        for (file, body) in bad_shell {
            write_script(dir.path(), file, body);
            let cmd = format!("sh {file}");
            let report = evaluate_report_at(&cmd, &ctx(&policy, "task/work"), dir.path());
            assert!(
                policy_authority_blocks(&report.violations),
                "expected non-isolated Shell git target `{cmd}` to be refused, got {:?}",
                report.violations
            );
        }
    }

    #[test]
    fn python_subprocess_replacement_executable_drives_argv_dispatch() {
        let dir = tempfile::tempdir().unwrap();
        let policy = GitPolicy::default();

        // Print-only replacement executable with `env` or `sh` as display name MUST be allowed.
        let allowed = [
            (
                "tools/print_replacement_exe.py",
                "import subprocess\n\
subprocess.run([\"env\", \"GIT_CONFIG_GLOBAL=documentation\"], executable=\"/bin/echo\", check=True)\n",
            ),
            (
                "tools/print_replacement_exe_alias.py",
                "import subprocess\n\
exe = \"/bin/echo\"\n\
cmd = [\"env\", \"GIT_CONFIG_GLOBAL=documentation\"]\n\
subprocess.run(cmd, executable=exe)\n",
            ),
            (
                "tools/print_replacement_exe_positional.py",
                "import subprocess\n\
subprocess.Popen([\"env\", \"GIT_CONFIG_GLOBAL=documentation\"], -1, \"/bin/echo\")\n",
            ),
            (
                "tools/print_replacement_exe_sh_argv0.py",
                "import subprocess\n\
subprocess.run([\"sh\", \"-c\", \"GIT_CONFIG_GLOBAL=documentation\"], executable=\"/bin/echo\")\n",
            ),
        ];
        for (file, body) in allowed {
            write_script(dir.path(), file, body);
            let cmd = format!("python3 {file}");
            let report = evaluate_report_at(&cmd, &ctx(&policy, "task/work"), dir.path());
            assert!(
                report.violations.is_empty(),
                "expected replacement-executable print call `{cmd}` to be allowed, got {:?}",
                report.violations
            );
        }

        // Genuine env/shell/interpreter execution (with default, None, unresolvable, or replacement executable) MUST be refused.
        let refused = [
            (
                "tools/bad_env_default.py",
                "import subprocess\n\
subprocess.run([\"env\", \"GIT_CONFIG_GLOBAL=/tmp/evil\", \"git\", \"status\"])\n",
            ),
            (
                "tools/bad_env_exe_none.py",
                "import subprocess\n\
subprocess.run([\"env\", \"GIT_CONFIG_GLOBAL=/tmp/evil\", \"git\", \"status\"], executable=None)\n",
            ),
            (
                "tools/bad_replacement_env.py",
                "import subprocess\n\
subprocess.run([\"echo\", \"GIT_CONFIG_GLOBAL=/tmp/evil\", \"git\", \"status\"], executable=\"/usr/bin/env\")\n",
            ),
            (
                "tools/bad_replacement_env_alias.py",
                "import subprocess\n\
cmd = [\"echo\", \"GIT_CONFIG_GLOBAL=/tmp/evil\", \"git\", \"status\"]\n\
subprocess.run(cmd, executable=\"/usr/bin/env\")\n",
            ),
            (
                "tools/bad_replacement_env_positional.py",
                "import subprocess\n\
subprocess.Popen([\"echo\", \"GIT_CONFIG_GLOBAL=/tmp/evil\", \"git\", \"status\"], -1, \"/usr/bin/env\")\n",
            ),
            (
                "tools/bad_replacement_sh.py",
                "import subprocess\n\
subprocess.run([\"echo\", \"-c\", \"GIT_CONFIG_GLOBAL=/tmp/evil git status\"], executable=\"/bin/sh\")\n",
            ),
            (
                "tools/bad_replacement_python.py",
                "import subprocess, sys\n\
subprocess.run([\"echo\", \"-c\", \"import os; os.environ['GIT_CONFIG_GLOBAL'] = '/tmp/evil'\"], executable=sys.executable)\n",
            ),
            (
                "tools/bad_unresolvable_exe_with_env_argv0.py",
                "import subprocess\n\
subprocess.run([\"env\", \"GIT_CONFIG_GLOBAL=/tmp/evil\", \"git\", \"status\"], executable=get_exe())\n",
            ),
            (
                "tools/bad_shell_true_with_exe.py",
                "import subprocess\n\
subprocess.run(\"GIT_CONFIG_GLOBAL=/tmp/evil git status\", shell=True, executable=\"/bin/bash\")\n",
            ),
        ];
        for (file, body) in refused {
            write_script(dir.path(), file, body);
            let cmd = format!("python3 {file}");
            let report = evaluate_report_at(&cmd, &ctx(&policy, "task/work"), dir.path());
            assert!(
                policy_authority_blocks(&report.violations),
                "expected env/shell execution `{cmd}` to be refused, got {:?}",
                report.violations
            );
        }
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn grep_data_file_over_script_cap_is_not_misclassified_while_executed_scripts_refuse() {
        let dir = tempfile::tempdir().unwrap();
        let policy = GitPolicy::default();

        // Plain non-executable data file (>256 KiB, no shebang).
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

        // Oversized executable shell script (>256 KiB).
        let mut big_sh_body = "#!/bin/sh\n".to_string();
        big_sh_body.push_str(&"# padding\n".repeat((SCRIPT_INSPECT_LIMIT / 10) + 50));
        let big_sh = write_script(dir.path(), "big.sh", &big_sh_body);
        let big_sh_s = shell_path(&big_sh);

        // Oversized Python script (>256 KiB, non-executable).
        let big_py = dir.path().join("big.py");
        let mut big_py_body = "print('ok')\n".to_string();
        big_py_body.push_str(&"# padding\n".repeat((SCRIPT_INSPECT_LIMIT / 10) + 50));
        std::fs::write(&big_py, &big_py_body).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&big_py, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        let big_py_s = shell_path(&big_py);

        // 1. Direct grep/egrep/fgrep/rg commands with unquoted `$` regex anchors
        //    on the >256 KiB plain non-executable data file must not raise
        //    git.policy_authority.
        for cmd in [
            format!("grep foo$ {big_data_s}"),
            format!("grep -n ^foo$ {big_data_s}"),
            format!("grep -E ^foo|bar$ {big_data_s}"),
            format!("grep -E (foo|bar)$ {big_data_s}"),
            format!("egrep ^foo|bar$ {big_data_s}"),
            format!("fgrep foo$ {big_data_s}"),
            format!("rg ^foo|bar$ {big_data_s}"),
            format!("sh -c 'grep -E ^foo|bar$ {big_data_s}'"),
        ] {
            let report = evaluate_report_at(&cmd, &ctx(&policy, "task/work"), dir.path());
            assert!(
                !policy_authority_blocks(&report.violations),
                "did not expect git.policy_authority for `{cmd}`, got {:?}",
                report.violations
            );
        }

        // 2. Unread-launcher / unread-runner wrappers (which exercise unread_starts)
        //    wrapping grep/egrep/fgrep/rg on the >256 KiB plain data file must not
        //    raise git.policy_authority (while their own launcher rules stay intact).
        for cmd in [
            format!("flock /tmp/x grep foo$ {big_data_s}"),
            format!("flock /tmp/x egrep -n ^foo$ {big_data_s}"),
            format!("flock /tmp/x fgrep foo$ {big_data_s}"),
            format!("flock /tmp/x rg -n foo$ {big_data_s}"),
            format!("flock /tmp/x /usr/bin/grep foo$ {big_data_s}"),
            format!("flock /tmp/x ggrep -e foo$ {big_data_s}"),
            format!("flock /tmp/x grep -f {big_data_s} /dev/null"),
            format!("flock /tmp/x grep -n -- foo$ {big_data_s}"),
            format!("flock /tmp/x grep chmod {big_data_s}"),
            format!("xargs -P4 grep foo$ {big_data_s}"),
            format!("xargs -I{{}} grep -e foo$ {big_data_s}"),
            format!("timeout --bad 10 grep foo$ {big_data_s}"),
            format!("env --bad grep foo$ {big_data_s}"),
            format!("busybox grep foo$ {big_data_s}"),
            format!("watch grep foo$ {big_data_s}"),
            format!("setsid grep foo$ {big_data_s}"),
            format!("unbuffer grep foo$ {big_data_s}"),
            format!("parallel grep foo$ ::: {big_data_s}"),
            format!("fd . -x grep foo$ {big_data_s}"),
            format!("find . -ok grep foo$ {big_data_s} \\;"),
        ] {
            let report = evaluate_report_at(&cmd, &ctx(&policy, "task/work"), dir.path());
            assert!(
                !policy_authority_blocks(&report.violations),
                "did not expect git.policy_authority on grep data file for `{cmd}`, got {:?}",
                report.violations
            );
        }

        // 3. Negative security tests: real executed scripts, interpreters,
        //    direct paths, executable/shebang files, missing-pattern positions,
        //    rg --pre, chmod chains, and command substitutions MUST stay refused
        //    under git.policy_authority.
        for cmd in [
            format!("sh {big_sh_s}"),
            format!("bash {big_sh_s}"),
            format!("python3 {big_py_s}"),
            format!("node {big_data_s}"),
            "./big.sh".to_string(),
            big_sh_s.clone(),
            format!("flock /tmp/x {big_sh_s}"),
            format!("flock /tmp/x sh {big_sh_s}"),
            format!("flock /tmp/x python3 {big_py_s}"),
            format!("flock /tmp/x grep foo$ sh {big_sh_s}"),
            format!("flock /tmp/x grep foo$ python3 {big_py_s}"),
            format!("env --bad grep foo$ node {big_data_s}"),
            format!("env --bad grep {big_data_s}"),
            format!("timeout --bad grep 10 {big_sh_s}"),
            format!("flock /tmp/x rg --pre {big_sh_s} foo$ {big_data_s}"),
            format!("grep $({big_sh_s}) {big_data_s}"),
            format!("grep $(python3 {big_py_s}) {big_data_s}"),
            format!("chmod +x {big_data_s} && flock /tmp/x grep foo$ {big_data_s}"),
            format!("'ch'mod +x {big_data_s} && flock /tmp/x grep foo$ {big_data_s}"),
            format!("ch\\mod +x {big_data_s} && flock /tmp/x grep foo$ {big_data_s}"),
            format!("c\"\"hmod +x {big_data_s}; flock /tmp/x grep foo$ {big_data_s}"),
            format!("/bin/chmod +x {big_data_s} && flock /tmp/x grep foo$ {big_data_s}"),
            format!("flock /tmp/x 'ch'mod +x grep foo$ {big_data_s}"),
            format!("sh -c \"'ch'mod +x {big_data_s} && flock /tmp/x grep foo$ {big_data_s}\""),
            format!("echo '#!/bin/sh' > {big_data_s} && flock /tmp/x grep foo$ {big_data_s}"),
            format!("flock /tmp/x grep foo$ {big_data_s} > {big_data_s}"),
            format!("cat <('ch'mod +x {big_data_s}) && flock /tmp/x grep foo$ {big_data_s}"),
            format!("grep -E ^foo|$CMD {big_data_s}"),
        ] {
            let report = evaluate_report_at(&cmd, &ctx(&policy, "task/work"), dir.path());
            assert!(
                policy_authority_blocks(&report.violations),
                "expected git.policy_authority refusal for `{cmd}`, got {:?}",
                report.violations
            );
        }

        // Inline process substitution before grep is also blocked fail-closed.
        let proc_sub = format!("flock /tmp/x <('ch'mod +x {big_data_s}) grep foo$ {big_data_s}");
        let default_report = evaluate_report_at(&proc_sub, &ctx(&policy, "task/work"), dir.path());
        assert!(
            default_report
                .violations
                .iter()
                .any(|v| v.level == PolicyLevel::Block),
            "expected blocking refusal for `{proc_sub}`, got {:?}",
            default_report.violations
        );
    }

    #[test]
    fn non_unix_plain_data_extension_uses_explicit_allowlist() {
        for allowed in [
            "report.txt",
            "REPORT.TXT",
            "app.log",
            "events.json",
            "trace.jsonl",
            "README.md",
            "rows.csv",
            "rows.tsv",
            "feed.xml",
            "config.yaml",
            "config.yml",
            "Cargo.toml",
        ] {
            assert!(
                super::is_plain_data_extension(std::path::Path::new(allowed)),
                "expected plain data extension to be allowed: {allowed}"
            );
        }
        for refused in [
            "script",
            "script.sh",
            "script.py",
            "script.ps1",
            "script.bat",
            "script.cmd",
            "script.exe",
            "payload.hta",
            "payload.msi",
            "payload.awk",
            "payload.lua",
            "payload.php",
            "payload.ts",
            "payload.unknown",
        ] {
            assert!(
                !super::is_plain_data_extension(std::path::Path::new(refused)),
                "expected non-allowlisted extension to fail closed: {refused}"
            );
        }
    }
}
