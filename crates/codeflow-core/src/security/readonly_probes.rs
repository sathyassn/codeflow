//! Fail-closed certification for narrow metadata-only `$(go env <KEY>)`
//! probes, exit-status checks, and static quoted heredoc commit messages under
//! `security.text_guard` and `security.secret_reads` (`CodeFlow` 4.1.1 guard
//! batch Part 2, item 2457).
//!
//! Each certified shape is parsed directly from the raw command string with a
//! small closed-world, allowlist-based grammar (like [`super::prose`]). Any
//! syntax, option, operand, expansion, redirection, variable assignment,
//! directory change, shell, or interpreter outside the grammar returns
//! `false`, leaving the strict guard refusals untouched. All independent
//! checks (`git_guard`, `startup`, `saved_state`, `dangerous`, `privilege`,
//! `outward`, `secret_reads`) still run unchanged.

/// Safe read-only `go env <KEY>` variables whose output is a cache, toolchain,
/// or build-target string rather than a secret store.
const SAFE_GO_ENV_KEYS: &[&str] = &[
    "GOMODCACHE",
    "GOCACHE",
    "GOPATH",
    "GOROOT",
    "GOTOOLDIR",
    "GOVERSION",
    "GOOS",
    "GOARCH",
    "GOBIN",
];

/// Metadata-only inspection programs that cannot read file contents when their
/// options stay within the allowlisted grammar. Only these programs (plus
/// `go env <SAFE_KEY>`) are eligible for `$(go env <KEY>)` probes, because
/// `go env` resolves at run time outside the guard.
const METADATA_ONLY_PROBE_PROGRAMS: &[&str] = &[
    "ls", "stat", "test", "[", "du", "find", "realpath", "readlink", "dirname", "basename", "echo",
    "printf", "true", "false", ":", "pwd", "which",
];

/// Read-only inspection and text-filter utilities allowed ONLY with strictly
/// literal arguments inside certified exit-status check chains (never with
/// `$(go env <KEY>)` probes).
const READONLY_FILTER_PROGRAMS: &[&str] = &[
    "head",
    "tail",
    "cat",
    "wc",
    "file",
    "grep",
    "egrep",
    "fgrep",
    "rg",
    "cut",
    "tr",
    "diff",
    "cmp",
    "shasum",
    "sha256sum",
    "md5",
    "md5sum",
    "cksum",
];

/// Safe read-only `git` global flags taking no value.
const SAFE_GIT_GLOBALS: &[&str] = &[
    "--no-pager",
    "-P",
    "--no-optional-locks",
    "--no-replace-objects",
    "--no-advice",
    "--no-lazy-fetch",
];

/// Safe `git commit` flags allowed when certifying a static quoted heredoc
/// commit message `git commit -m "$(cat <<'EOF'\n...\nEOF\n)"`.
/// Deliberately excludes `-n`, `--no-verify`, `-c`, `-C`, `-F`, `--file`,
/// `--config-env`, and `--git-dir`.
const SAFE_GIT_COMMIT_FLAGS: &[&str] = &[
    "-a",
    "--all",
    "-s",
    "--signoff",
    "-o",
    "--only",
    "--allow-empty",
    "--allow-empty-message",
    "--no-edit",
    "--amend",
    "--quiet",
    "-q",
    "--verbose",
    "-v",
];

/// Returns `true` when `name` is one of the metadata-only probe programs that
/// cannot read file contents under the certified `$(go env <KEY>)` grammar.
#[must_use]
pub(crate) fn is_metadata_only_probe_program(name: &str) -> bool {
    METADATA_ONLY_PROBE_PROGRAMS.contains(&name)
}

/// Returns `true` when `raw` is a certified metadata-only `$(go env <KEY>)`
/// probe, a certified check/read-only command followed by a final `; echo` of
/// `$?`, or a `git commit` whose `-m` value is a static quoted heredoc
/// `$(cat <<'EOF'\n...\nEOF\n)`.
#[must_use]
pub(crate) fn certifies_text_guard(raw: &str) -> bool {
    is_certified_go_env_probe(raw)
        || is_certified_exit_status_check(raw)
        || is_certified_static_heredoc_commit(raw)
}

/// Returns `true` when `raw` is strictly a metadata-only inspection line using
/// `$(go env <SAFE_KEY>)` (optionally with a safe, traversal-free relative
/// suffix) with zero content-reading programs, zero file-reading flags, zero
/// unquoted globs or tildes, and zero writes, redirects, assignments, shells,
/// or interpreters.
#[must_use]
pub(crate) fn is_certified_go_env_probe(raw: &str) -> bool {
    if raw.contains(['\0', '\r', '\n', '`']) {
        return false;
    }
    let Some(segments) = split_simple_chain_with_seps(raw) else {
        return false;
    };
    if segments.is_empty() {
        return false;
    }
    let mut saw_go_env_sub = false;
    for (_, segment) in &segments {
        let Some(words) = lex_simple_words(segment) else {
            return false;
        };
        let Some((program, args)) = words.split_first() else {
            return false;
        };
        if !program.is_valid_program_word() {
            return false;
        }
        let prog = program.raw.as_str();
        if prog == "go" {
            if !is_safe_go_env_invocation(args) {
                return false;
            }
            continue;
        }
        if !METADATA_ONLY_PROBE_PROGRAMS.contains(&prog) {
            return false;
        }
        let Some(check_args) = strip_closing_bracket(prog, args) else {
            return false;
        };
        for arg in check_args {
            match classify_go_env_arg(arg) {
                GoEnvArg::Literal => {}
                GoEnvArg::CertifiedProbe => saw_go_env_sub = true,
                GoEnvArg::Disallowed => return false,
            }
        }
        if !validate_metadata_probe_args(prog, args) {
            return false;
        }
    }
    saw_go_env_sub
}

/// Returns `true` when `raw` is one or more certified check or read-only
/// commands with strictly literal arguments (no shell expansions, globs, or
/// tildes) followed by a final `; echo` of `$?` (such as
/// `go test ./...; echo exit=$?` or `git status --short; echo $?`).
#[must_use]
pub(crate) fn is_certified_exit_status_check(raw: &str) -> bool {
    if raw.contains(['\0', '\r', '\n', '`']) || raw.contains("$(") {
        return false;
    }
    let Some(segments) = split_simple_chain_with_seps(raw) else {
        return false;
    };
    if segments.len() < 2 {
        return false;
    }
    let Some(((final_sep, final_segment), earlier)) = segments.split_last() else {
        return false;
    };
    if *final_sep != Some(ChainSep::Semi) {
        return false;
    }
    let Some(last_words) = lex_simple_words(final_segment) else {
        return false;
    };
    let Some((last_prog, last_args)) = last_words.split_first() else {
        return false;
    };
    if !last_prog.is_plain_literal()
        || last_prog.raw != "echo"
        || !last_args.iter().any(is_exit_status_arg)
        || !validate_exit_status_echo(last_args)
    {
        return false;
    }
    for (_, segment) in earlier {
        let Some(words) = lex_simple_words(segment) else {
            return false;
        };
        let Some((program, args)) = words.split_first() else {
            return false;
        };
        if !program.is_valid_program_word() {
            return false;
        }
        let prog = program.raw.as_str();
        if !all_strict_literals(prog, args) {
            return false;
        }
        if !is_certified_check_command(prog, args) {
            return false;
        }
    }
    true
}

/// Returns `true` when `raw` is a single `git commit` command whose `-m`
/// message is `"$(cat <<'DELIM'\n...\nDELIM\n)"` (or `<<"DELIM"`), with zero
/// shell expansion in the heredoc body and only safe literal flags/paths.
#[must_use]
pub(crate) fn is_certified_static_heredoc_commit(raw: &str) -> bool {
    let mut trimmed = raw;
    while let Some(rest) = trimmed.strip_suffix('\n') {
        trimmed = rest;
    }
    if trimmed.contains('\0') {
        return false;
    }
    let Some((first_line, rest)) = trimmed.split_once('\n') else {
        return false;
    };
    let Some(marker_pos) = first_line.find("\"$(cat <<") else {
        return false;
    };
    let prefix = &first_line[..marker_pos];
    let after_cat = &first_line[marker_pos + "\"$(cat <<".len()..];
    let Some((quote, after_quote)) = after_cat
        .strip_prefix('\'')
        .map(|s| ('\'', s))
        .or_else(|| after_cat.strip_prefix('"').map(|s| ('"', s)))
    else {
        return false;
    };
    let Some(delim) = after_quote.strip_suffix(quote) else {
        return false;
    };
    if delim.is_empty()
        || !delim
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    {
        return false;
    }
    let Some(body_and_close) = rest.strip_suffix(")\"") else {
        return false;
    };
    let body_without_nl = body_and_close.strip_suffix('\n').unwrap_or(body_and_close);
    let mut lines: Vec<&str> = body_without_nl.split('\n').collect();
    if lines.pop() != Some(delim) {
        return false;
    }
    if lines.contains(&delim) {
        return false;
    }
    let mut prefix_trimmed = prefix;
    while let Some(rest) = prefix_trimmed.strip_suffix([' ', '\t']) {
        prefix_trimmed = rest;
    }
    if prefix_trimmed.contains([';', '|', '&', '>', '<', '`', '$', '(', ')']) {
        return false;
    }
    let Some(words) = lex_simple_words(prefix_trimmed) else {
        return false;
    };
    if words.len() < 3 || !words.iter().all(SimpleWord::is_strict_literal) {
        return false;
    }
    if !words[0].is_plain_literal() || words[0].raw != "git" {
        return false;
    }
    let mut idx = 1;
    while idx < words.len() && SAFE_GIT_GLOBALS.contains(&words[idx].raw.as_str()) {
        idx += 1;
    }
    if words.get(idx).map(|w| w.raw.as_str()) != Some("commit") {
        return false;
    }
    idx += 1;
    let Some(last) = words.last() else {
        return false;
    };
    if !matches!(last.raw.as_str(), "-m" | "--message") {
        return false;
    }
    let middle = &words[idx..words.len() - 1];
    let mut i = 0;
    while i < middle.len() {
        let word = middle[i].raw.as_str();
        if word == "-m" || word == "--message" {
            i += 2;
            if i > middle.len() {
                return false;
            }
            continue;
        }
        if word.starts_with("-m") || word.starts_with("--message=") {
            i += 1;
            continue;
        }
        if SAFE_GIT_COMMIT_FLAGS.contains(&word) {
            i += 1;
            continue;
        }
        return false;
    }
    true
}

/// Separator immediately preceding a chain segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChainSep {
    Semi,
    And,
    Or,
    Pipe,
}

/// One lexed word from a simple command segment.
#[derive(Debug, Clone)]
struct SimpleWord {
    raw: String,
    quoted: bool,
    has_expansion: bool,
    has_unquoted_glob_or_tilde: bool,
    /// When the word is `"$(...)"` or `$(...)` with an optional trailing
    /// literal suffix, records `(inner_cmd, suffix)`.
    sub_and_suffix: Option<(String, String)>,
}

impl SimpleWord {
    fn is_plain_literal(&self) -> bool {
        !self.quoted
            && !self.has_expansion
            && !self.has_unquoted_glob_or_tilde
            && !self.raw.is_empty()
            && !self.raw.contains([
                '=', '*', '?', '[', ']', '{', '}', '~', '^', '(', ')', '`', '\\',
            ])
    }

    fn is_valid_program_word(&self) -> bool {
        self.is_plain_literal() || (!self.quoted && !self.has_expansion && self.raw == "[")
    }

    fn is_strict_literal(&self) -> bool {
        !self.has_expansion
            && !self.has_unquoted_glob_or_tilde
            && self.sub_and_suffix.is_none()
            && !self.raw.contains('`')
    }

    fn is_closing_bracket(&self) -> bool {
        !self.quoted && !self.has_expansion && self.raw == "]"
    }
}

fn strip_closing_bracket<'a>(prog: &str, args: &'a [SimpleWord]) -> Option<&'a [SimpleWord]> {
    if prog == "[" {
        let (last, rest) = args.split_last()?;
        if !last.is_closing_bracket() {
            return None;
        }
        Some(rest)
    } else {
        Some(args)
    }
}

fn all_strict_literals(prog: &str, args: &[SimpleWord]) -> bool {
    let Some(check_args) = strip_closing_bracket(prog, args) else {
        return false;
    };
    check_args.iter().all(SimpleWord::is_strict_literal)
}

enum GoEnvArg {
    Literal,
    CertifiedProbe,
    Disallowed,
}

fn classify_go_env_arg(word: &SimpleWord) -> GoEnvArg {
    if word.is_strict_literal() {
        return GoEnvArg::Literal;
    }
    if word.has_unquoted_glob_or_tilde {
        return GoEnvArg::Disallowed;
    }
    let Some((inner, suffix)) = &word.sub_and_suffix else {
        return GoEnvArg::Disallowed;
    };
    if !is_safe_go_env_command_text(inner) {
        return GoEnvArg::Disallowed;
    }
    if !is_safe_probe_suffix(suffix) {
        return GoEnvArg::Disallowed;
    }
    GoEnvArg::CertifiedProbe
}

fn is_safe_go_env_command_text(inner: &str) -> bool {
    if inner.contains([';', '|', '&', '>', '<', '`', '$', '\n', '\r', '\0']) {
        return false;
    }
    let Some(words) = lex_simple_words(inner) else {
        return false;
    };
    let Some((program, args)) = words.split_first() else {
        return false;
    };
    program.is_plain_literal() && program.raw == "go" && is_safe_go_env_invocation(args)
}

fn is_safe_go_env_invocation(args: &[SimpleWord]) -> bool {
    let Some((sub, keys)) = args.split_first() else {
        return false;
    };
    if !sub.is_plain_literal() || sub.raw != "env" || keys.is_empty() {
        return false;
    }
    keys.iter()
        .all(|key| key.is_plain_literal() && SAFE_GO_ENV_KEYS.contains(&key.raw.as_str()))
}

fn is_secret_path_component(segment: &str) -> bool {
    let lower = segment.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        ".ssh"
            | ".aws"
            | ".gnupg"
            | ".kube"
            | ".codex"
            | ".claude"
            | ".grok"
            | ".codeflow"
            | ".git"
            | ".netrc"
            | ".npmrc"
            | ".pypirc"
            | ".env"
            | "id_rsa"
            | "id_ed25519"
            | "id_ecdsa"
            | "id_dsa"
            | "auth.json"
            | "credentials"
            | "credentials.json"
            | "policy.json"
            | "settings.json"
            | "settings.local.json"
            | "known_hosts"
            | "authorized_keys"
    ) || lower.starts_with(".env.")
        || std::path::Path::new(segment)
            .extension()
            .is_some_and(|ext| {
                ext.eq_ignore_ascii_case("pem")
                    || ext.eq_ignore_ascii_case("key")
                    || ext.eq_ignore_ascii_case("p12")
                    || ext.eq_ignore_ascii_case("pfx")
            })
}

fn is_safe_probe_suffix(suffix: &str) -> bool {
    if suffix.is_empty() {
        return true;
    }
    if !suffix.starts_with('/') {
        return false;
    }
    if suffix.contains(['*', '?', '[', ']', '{', '}', '~', '$', '`', '(', ')', '\\']) {
        return false;
    }
    for segment in suffix.split('/') {
        if segment == ".." || is_secret_path_component(segment) {
            return false;
        }
    }
    true
}

fn is_ascii_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn is_signed_digits(s: &str) -> bool {
    let digits = s.strip_prefix('+').unwrap_or(s);
    is_ascii_digits(digits)
}

fn is_short_cluster(word: &str, allowed: &str) -> bool {
    word.starts_with('-')
        && !word.starts_with("--")
        && word.len() > 1
        && word[1..].chars().all(|c| allowed.contains(c))
}

fn is_safe_ident(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('-')
        && !s.contains("..")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':' | b'@'))
}

fn is_safe_feature_list(s: &str) -> bool {
    !s.is_empty()
        && !s.contains("..")
        && s.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b',' | b' ' | b'/' | b':')
        })
}

fn is_safe_go_tags(s: &str) -> bool {
    !s.is_empty()
        && !s.contains("..")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b',' | b' ' | b'.'))
}

fn is_safe_go_pkg_pattern(s: &str) -> bool {
    if s.is_empty() || s.starts_with('-') || s.starts_with('/') || s.starts_with('~') {
        return false;
    }
    for seg in s.split('/') {
        if seg == ".." || is_secret_path_component(seg) {
            return false;
        }
    }
    true
}

fn is_safe_repo_path(s: &str) -> bool {
    if s.is_empty() || s.starts_with('/') || s.starts_with('~') || s.starts_with(":(") {
        return false;
    }
    for seg in s.split('/') {
        if seg == ".." || is_secret_path_component(seg) {
            return false;
        }
    }
    true
}

fn is_safe_git_rev_or_path(s: &str) -> bool {
    if s.is_empty() || s.starts_with('/') || s.starts_with('~') || s.starts_with(":(") {
        return false;
    }
    for seg in s.split('/') {
        if seg == ".." || is_secret_path_component(seg) {
            return false;
        }
    }
    true
}

fn validate_metadata_probe_args(prog: &str, args: &[SimpleWord]) -> bool {
    match prog {
        "ls" => validate_ls_args(args),
        "stat" => validate_stat_args(args),
        "du" => validate_du_args(args),
        "find" => validate_find_args(args),
        "test" | "[" => validate_test_args(prog, args),
        "realpath" | "readlink" => validate_path_resolve_args(args),
        "dirname" | "basename" => validate_name_split_args(prog, args),
        "which" => validate_which_args(args),
        "pwd" => {
            args.is_empty() || (args.len() == 1 && matches!(args[0].raw.as_str(), "-L" | "-P"))
        }
        "true" | "false" => args.is_empty(),
        ":" => true,
        "echo" => args
            .first()
            .is_none_or(|first| !first.raw.starts_with('-') || first.raw == "-n"),
        "printf" => args.first().is_some_and(|fmt| {
            fmt.is_strict_literal() && !fmt.raw.starts_with('-') && safe_printf_format(&fmt.raw)
        }),
        _ => false,
    }
}

fn validate_ls_args(args: &[SimpleWord]) -> bool {
    let mut end_opts = false;
    for arg in args {
        let text = arg.raw.as_str();
        if end_opts || !text.starts_with('-') || text == "-" {
            continue;
        }
        if text == "--" {
            end_opts = true;
            continue;
        }
        let ok = is_short_cluster(text, "aAbBcCdDfFgGhHilLmMnNoOpPqQrRsStTuUvWxX1")
            || matches!(
                text,
                "--all"
                    | "--almost-all"
                    | "--human-readable"
                    | "--long"
                    | "--directory"
                    | "--reverse"
                    | "--recursive"
                    | "--classify"
                    | "--color"
                    | "--color=auto"
                    | "--color=always"
                    | "--color=never"
                    | "--one"
                    | "--size"
                    | "--full-time"
            );
        if !ok {
            return false;
        }
    }
    true
}

fn validate_stat_args(args: &[SimpleWord]) -> bool {
    let mut i = 0;
    let mut end_opts = false;
    while i < args.len() {
        let text = args[i].raw.as_str();
        if end_opts || !text.starts_with('-') || text == "-" {
            i += 1;
            continue;
        }
        if text == "--" {
            end_opts = true;
            i += 1;
            continue;
        }
        if matches!(text, "-f" | "-c" | "--format" | "--printf") {
            i += 2;
            if i > args.len() {
                return false;
            }
            continue;
        }
        let ok = is_short_cluster(text, "Fnqrstx")
            || text.starts_with("--format=")
            || text.starts_with("--printf=")
            || text == "--terse";
        if !ok {
            return false;
        }
        i += 1;
    }
    true
}

fn validate_du_args(args: &[SimpleWord]) -> bool {
    let mut i = 0;
    let mut end_opts = false;
    while i < args.len() {
        let text = args[i].raw.as_str();
        if end_opts || !text.starts_with('-') || text == "-" {
            i += 1;
            continue;
        }
        if text == "--" {
            end_opts = true;
            i += 1;
            continue;
        }
        if matches!(text, "-d" | "--max-depth") {
            let Some(val) = args.get(i + 1) else {
                return false;
            };
            if !is_ascii_digits(&val.raw) {
                return false;
            }
            i += 2;
            continue;
        }
        if let Some(val) = text.strip_prefix("--max-depth=") {
            if !is_ascii_digits(val) {
                return false;
            }
            i += 1;
            continue;
        }
        // Deliberately excludes `X` (`--exclude-from`), `--files0-from`, `L`, `H`.
        let ok = is_short_cluster(text, "aAbBcCdDhHkKmMsSx0")
            || matches!(
                text,
                "--all"
                    | "--bytes"
                    | "--total"
                    | "--human-readable"
                    | "--summarize"
                    | "--one-file-system"
                    | "--apparent-size"
            );
        if !ok {
            return false;
        }
        i += 1;
    }
    true
}

fn validate_find_args(args: &[SimpleWord]) -> bool {
    let mut i = 0;
    while i < args.len() {
        let text = args[i].raw.as_str();
        if !text.starts_with('-') || text == "-" {
            i += 1;
            continue;
        }
        match text {
            "-maxdepth" | "-mindepth" => {
                let Some(val) = args.get(i + 1) else {
                    return false;
                };
                if !is_ascii_digits(&val.raw) {
                    return false;
                }
                i += 2;
            }
            "-type" => {
                let Some(val) = args.get(i + 1) else {
                    return false;
                };
                if !matches!(val.raw.as_str(), "f" | "d" | "l" | "b" | "c" | "p" | "s") {
                    return false;
                }
                i += 2;
            }
            "-name" | "-iname" | "-path" | "-ipath" | "-size" => {
                if i + 1 >= args.len() {
                    return false;
                }
                i += 2;
            }
            "-depth" | "-empty" | "-readable" | "-writable" | "-executable" | "-xdev"
            | "-mount" | "-prune" | "-print" | "-print0" | "-ls" | "-not" | "-and" | "-a"
            | "-or" | "-o" | "-P" => {
                i += 1;
            }
            _ => return false,
        }
    }
    true
}

fn validate_test_args(prog: &str, args: &[SimpleWord]) -> bool {
    let Some(inner) = strip_closing_bracket(prog, args) else {
        return false;
    };
    for arg in inner {
        let text = arg.raw.as_str();
        if text.starts_with('-')
            && !matches!(
                text,
                "-e" | "-f"
                    | "-d"
                    | "-L"
                    | "-h"
                    | "-r"
                    | "-w"
                    | "-x"
                    | "-s"
                    | "-z"
                    | "-n"
                    | "-b"
                    | "-c"
                    | "-p"
                    | "-S"
                    | "-nt"
                    | "-ot"
                    | "-ef"
                    | "-eq"
                    | "-ne"
                    | "-lt"
                    | "-le"
                    | "-gt"
                    | "-ge"
                    | "-a"
                    | "-o"
            )
        {
            return false;
        }
    }
    true
}

fn validate_path_resolve_args(args: &[SimpleWord]) -> bool {
    let mut end_opts = false;
    for arg in args {
        let text = arg.raw.as_str();
        if end_opts || !text.starts_with('-') || text == "-" {
            continue;
        }
        if text == "--" {
            end_opts = true;
            continue;
        }
        let ok = is_short_cluster(text, "efmnqs")
            || matches!(
                text,
                "--canonicalize"
                    | "--canonicalize-existing"
                    | "--canonicalize-missing"
                    | "--no-newline"
                    | "--quiet"
                    | "--silent"
                    | "--no-symlinks"
            );
        if !ok {
            return false;
        }
    }
    true
}

fn validate_name_split_args(prog: &str, args: &[SimpleWord]) -> bool {
    let mut i = 0;
    let mut end_opts = false;
    while i < args.len() {
        let text = args[i].raw.as_str();
        if end_opts || !text.starts_with('-') || text == "-" {
            i += 1;
            continue;
        }
        if text == "--" {
            end_opts = true;
            i += 1;
            continue;
        }
        if prog == "basename" && text == "-s" {
            i += 2;
            if i > args.len() {
                return false;
            }
            continue;
        }
        let ok = matches!(text, "-a" | "-z" | "--multiple" | "--zero")
            || (prog == "basename" && text.starts_with("--suffix="));
        if !ok {
            return false;
        }
        i += 1;
    }
    true
}

fn validate_which_args(args: &[SimpleWord]) -> bool {
    let mut end_opts = false;
    for arg in args {
        let text = arg.raw.as_str();
        if end_opts || !text.starts_with('-') {
            continue;
        }
        if text == "--" {
            end_opts = true;
            continue;
        }
        if !is_short_cluster(text, "as") {
            return false;
        }
    }
    true
}

fn safe_printf_format(format: &str) -> bool {
    let mut chars = format.chars();
    while let Some(c) = chars.next() {
        match c {
            '%' if !matches!(chars.next(), Some('s' | '%')) => return false,
            '\\' if !matches!(chars.next(), Some('n' | 't' | '\\')) => return false,
            _ => {}
        }
    }
    true
}

fn validate_readonly_filter_args(prog: &str, args: &[SimpleWord]) -> bool {
    match prog {
        "head" | "tail" => validate_head_tail_args(prog, args),
        "cat" => validate_simple_flag_tool(
            args,
            "nbsvetAETu",
            &[
                "--number",
                "--number-nonblank",
                "--squeeze-blank",
                "--show-ends",
                "--show-tabs",
                "--show-nonprinting",
                "--show-all",
            ],
        ),
        "wc" => validate_simple_flag_tool(
            args,
            "lwcmL",
            &[
                "--lines",
                "--words",
                "--bytes",
                "--chars",
                "--max-line-length",
            ],
        ),
        "file" => validate_simple_flag_tool(
            args,
            "biIhn",
            &[
                "--brief",
                "--mime",
                "--mime-type",
                "--mime-encoding",
                "--no-dereference",
            ],
        ),
        "grep" | "egrep" | "fgrep" => validate_grep_args(args),
        "rg" => validate_rg_args(args),
        "cut" => validate_cut_args(args),
        "tr" => validate_simple_flag_tool(
            args,
            "dscC",
            &["--delete", "--squeeze-repeats", "--complement"],
        ),
        "diff" => validate_diff_args(args),
        "cmp" => validate_simple_flag_tool(args, "sl", &["--silent", "--quiet", "--verbose"]),
        "shasum" => validate_shasum_args(args),
        "sha256sum" | "md5sum" | "md5" | "cksum" => {
            validate_simple_flag_tool(args, "btqr", &["--binary", "--text", "--tag"])
        }
        _ => false,
    }
}

fn validate_simple_flag_tool(args: &[SimpleWord], short: &str, long: &[&str]) -> bool {
    let mut end_opts = false;
    for arg in args {
        let text = arg.raw.as_str();
        if end_opts || !text.starts_with('-') || text == "-" {
            continue;
        }
        if text == "--" {
            end_opts = true;
            continue;
        }
        if !is_short_cluster(text, short) && !long.contains(&text) {
            return false;
        }
    }
    true
}

fn validate_head_tail_args(prog: &str, args: &[SimpleWord]) -> bool {
    let mut i = 0;
    let mut end_opts = false;
    let check_num = |val: &str| {
        if prog == "tail" {
            is_signed_digits(val)
        } else {
            is_ascii_digits(val)
        }
    };
    while i < args.len() {
        let text = args[i].raw.as_str();
        if end_opts || !text.starts_with('-') || text == "-" {
            i += 1;
            continue;
        }
        if text == "--" {
            end_opts = true;
            i += 1;
            continue;
        }
        if matches!(text, "-n" | "-c" | "--lines" | "--bytes") {
            let Some(val) = args.get(i + 1) else {
                return false;
            };
            if !check_num(&val.raw) {
                return false;
            }
            i += 2;
            continue;
        }
        if let Some(val) = text
            .strip_prefix("-n")
            .or_else(|| text.strip_prefix("-c"))
            .or_else(|| text.strip_prefix("--lines="))
            .or_else(|| text.strip_prefix("--bytes="))
        {
            if !check_num(val) {
                return false;
            }
            i += 1;
            continue;
        }
        if text.len() > 1 && is_ascii_digits(&text[1..]) {
            i += 1;
            continue;
        }
        if matches!(text, "-q" | "-v" | "--quiet" | "--silent" | "--verbose") {
            i += 1;
            continue;
        }
        return false;
    }
    true
}

fn validate_grep_args(args: &[SimpleWord]) -> bool {
    let mut i = 0;
    let mut end_opts = false;
    while i < args.len() {
        let text = args[i].raw.as_str();
        if end_opts || !text.starts_with('-') || text == "-" {
            i += 1;
            continue;
        }
        if text == "--" {
            end_opts = true;
            i += 1;
            continue;
        }
        if matches!(text, "-e" | "--regexp") {
            i += 2;
            if i > args.len() {
                return false;
            }
            continue;
        }
        if matches!(text, "-m" | "-A" | "-B" | "-C" | "--max-count") {
            let Some(val) = args.get(i + 1) else {
                return false;
            };
            if !is_ascii_digits(&val.raw) {
                return false;
            }
            i += 2;
            continue;
        }
        if let Some(val) = text
            .strip_prefix("-m")
            .or_else(|| text.strip_prefix("-A"))
            .or_else(|| text.strip_prefix("-B"))
            .or_else(|| text.strip_prefix("-C"))
            .or_else(|| text.strip_prefix("--max-count="))
        {
            if !is_ascii_digits(val) {
                return false;
            }
            i += 1;
            continue;
        }
        // Deliberately excludes `-f` / `--file`.
        let ok = is_short_cluster(text, "EFGPiwvclLnqHsroI")
            || text.starts_with("-e")
            || text.starts_with("--regexp=")
            || matches!(
                text,
                "--extended-regexp"
                    | "--fixed-strings"
                    | "--basic-regexp"
                    | "--perl-regexp"
                    | "--ignore-case"
                    | "--word-regexp"
                    | "--line-regexp"
                    | "--invert-match"
                    | "--count"
                    | "--files-with-matches"
                    | "--files-without-match"
                    | "--line-number"
                    | "--quiet"
                    | "--silent"
                    | "--with-filename"
                    | "--no-filename"
                    | "--no-messages"
                    | "--recursive"
                    | "--only-matching"
                    | "--color"
                    | "--color=auto"
                    | "--color=never"
                    | "--color=always"
            );
        if !ok {
            return false;
        }
        i += 1;
    }
    true
}

fn validate_rg_args(args: &[SimpleWord]) -> bool {
    let mut i = 0;
    let mut end_opts = false;
    while i < args.len() {
        let text = args[i].raw.as_str();
        if end_opts || !text.starts_with('-') || text == "-" {
            i += 1;
            continue;
        }
        if text == "--" {
            end_opts = true;
            i += 1;
            continue;
        }
        if matches!(
            text,
            "-e" | "--regexp" | "-g" | "--glob" | "-t" | "--type" | "-T" | "--type-not"
        ) {
            i += 2;
            if i > args.len() {
                return false;
            }
            continue;
        }
        if matches!(text, "-m" | "-A" | "-B" | "-C" | "--max-count") {
            let Some(val) = args.get(i + 1) else {
                return false;
            };
            if !is_ascii_digits(&val.raw) {
                return false;
            }
            i += 2;
            continue;
        }
        if let Some(val) = text.strip_prefix("--max-count=") {
            if !is_ascii_digits(val) {
                return false;
            }
            i += 1;
            continue;
        }
        // Deliberately excludes `--pre`, `--pre-glob`, `-f`/`--file`, `-z`/`--search-zip`.
        let ok = is_short_cluster(text, "niFqclvworsHIS")
            || text.starts_with("-e")
            || text.starts_with("-g")
            || text.starts_with("-t")
            || text.starts_with("-T")
            || text.starts_with("--regexp=")
            || text.starts_with("--glob=")
            || text.starts_with("--type=")
            || text.starts_with("--type-not=")
            || matches!(
                text,
                "--line-number"
                    | "--ignore-case"
                    | "--smart-case"
                    | "--fixed-strings"
                    | "--quiet"
                    | "--count"
                    | "--files"
                    | "--files-with-matches"
                    | "--files-without-match"
                    | "--invert-match"
                    | "--word-regexp"
                    | "--only-matching"
                    | "--no-heading"
                    | "--with-filename"
                    | "--no-filename"
                    | "--color"
                    | "--color=auto"
                    | "--color=never"
                    | "--color=always"
            );
        if !ok {
            return false;
        }
        i += 1;
    }
    true
}

fn validate_cut_args(args: &[SimpleWord]) -> bool {
    let mut i = 0;
    let mut end_opts = false;
    while i < args.len() {
        let text = args[i].raw.as_str();
        if end_opts || !text.starts_with('-') || text == "-" {
            i += 1;
            continue;
        }
        if text == "--" {
            end_opts = true;
            i += 1;
            continue;
        }
        if matches!(
            text,
            "-d" | "-f" | "-c" | "-b" | "--delimiter" | "--fields" | "--characters" | "--bytes"
        ) {
            i += 2;
            if i > args.len() {
                return false;
            }
            continue;
        }
        let ok = matches!(text, "-s" | "--only-delimited")
            || text.starts_with("-d")
            || text.starts_with("-f")
            || text.starts_with("-c")
            || text.starts_with("-b")
            || text.starts_with("--delimiter=")
            || text.starts_with("--fields=")
            || text.starts_with("--characters=")
            || text.starts_with("--bytes=");
        if !ok {
            return false;
        }
        i += 1;
    }
    true
}

fn validate_diff_args(args: &[SimpleWord]) -> bool {
    let mut i = 0;
    let mut end_opts = false;
    while i < args.len() {
        let text = args[i].raw.as_str();
        if end_opts || !text.starts_with('-') || text == "-" {
            i += 1;
            continue;
        }
        if text == "--" {
            end_opts = true;
            i += 1;
            continue;
        }
        if text == "-U" {
            let Some(val) = args.get(i + 1) else {
                return false;
            };
            if !is_ascii_digits(&val.raw) {
                return false;
            }
            i += 2;
            continue;
        }
        if let Some(val) = text
            .strip_prefix("-U")
            .or_else(|| text.strip_prefix("--unified="))
        {
            if !is_ascii_digits(val) {
                return false;
            }
            i += 1;
            continue;
        }
        let ok = is_short_cluster(text, "uqrwbiBN")
            || matches!(
                text,
                "--unified"
                    | "--brief"
                    | "--recursive"
                    | "--ignore-all-space"
                    | "--ignore-space-change"
                    | "--ignore-blank-lines"
                    | "--ignore-case"
                    | "--color"
                    | "--color=auto"
                    | "--color=never"
                    | "--color=always"
            );
        if !ok {
            return false;
        }
        i += 1;
    }
    true
}

fn validate_shasum_args(args: &[SimpleWord]) -> bool {
    let mut i = 0;
    let mut end_opts = false;
    let valid_alg = |v: &str| matches!(v, "1" | "224" | "256" | "384" | "512");
    while i < args.len() {
        let text = args[i].raw.as_str();
        if end_opts || !text.starts_with('-') || text == "-" {
            i += 1;
            continue;
        }
        if text == "--" {
            end_opts = true;
            i += 1;
            continue;
        }
        if matches!(text, "-a" | "--algorithm") {
            let Some(val) = args.get(i + 1) else {
                return false;
            };
            if !valid_alg(&val.raw) {
                return false;
            }
            i += 2;
            continue;
        }
        if let Some(val) = text.strip_prefix("--algorithm=") {
            if !valid_alg(val) {
                return false;
            }
            i += 1;
            continue;
        }
        if matches!(text, "-b" | "-t" | "--binary" | "--text") {
            i += 1;
            continue;
        }
        return false;
    }
    true
}

fn is_exit_status_arg(word: &SimpleWord) -> bool {
    word.has_expansion && word.raw.contains("$?")
}

fn validate_exit_status_echo(args: &[SimpleWord]) -> bool {
    if args.is_empty() {
        return false;
    }
    if args[0].raw.starts_with('-') && args[0].raw != "-n" {
        return false;
    }
    let mut saw_status = false;
    for arg in args {
        if arg.has_unquoted_glob_or_tilde {
            return false;
        }
        if !arg.has_expansion {
            if !arg.is_strict_literal() {
                return false;
            }
            continue;
        }
        if arg.sub_and_suffix.is_some() {
            return false;
        }
        if !arg.raw.contains("$?") {
            return false;
        }
        saw_status = true;
        // Only `$?` is permitted as an expansion; every other `$` (including
        // `${?...}`, `$HOME`, `$(...)`, `$1`) is rejected.
        let rest = arg.raw.replace("$?", "");
        if rest.contains(['$', '`', '\\']) {
            return false;
        }
        if !rest.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'=' | b':' | b' ' | b'.' | b'/')
        }) {
            return false;
        }
    }
    saw_status
}

fn is_certified_check_command(prog: &str, args: &[SimpleWord]) -> bool {
    if METADATA_ONLY_PROBE_PROGRAMS.contains(&prog) {
        return validate_metadata_probe_args(prog, args);
    }
    if READONLY_FILTER_PROGRAMS.contains(&prog) {
        return validate_readonly_filter_args(prog, args);
    }
    match prog {
        "go" => validate_go_check_args(args),
        "cargo" => validate_cargo_check_args(args),
        "git" => is_certified_readonly_git(args),
        _ => false,
    }
}

/// Normalize a Go flag name (`-flag` or `--flag`), returning `None` if it is
/// not a flag or is `--`.
fn parse_go_flag(word: &str) -> Option<(&str, Option<&str>)> {
    if word == "-" || word == "--" {
        return None;
    }
    let stripped = word.strip_prefix("--").or_else(|| word.strip_prefix('-'))?;
    if stripped.is_empty() || stripped.starts_with('-') {
        return None;
    }
    match stripped.split_once('=') {
        Some((name, value)) => Some((name, Some(value))),
        None => Some((stripped, None)),
    }
}

fn validate_go_check_args(args: &[SimpleWord]) -> bool {
    let Some((sub, rest)) = args.split_first() else {
        return false;
    };
    if !sub.is_plain_literal() {
        return false;
    }
    match sub.raw.as_str() {
        "version" => rest.is_empty(),
        "env" => is_safe_go_env_invocation(args),
        "test" => validate_go_test_args(rest),
        "vet" => validate_go_vet_args(rest),
        "list" => validate_go_list_args(rest),
        _ => false,
    }
}

fn validate_go_test_args(args: &[SimpleWord]) -> bool {
    let mut i = 0;
    while i < args.len() {
        let text = args[i].raw.as_str();
        if !text.starts_with('-') {
            if !is_safe_go_pkg_pattern(text) {
                return false;
            }
            i += 1;
            continue;
        }
        let Some((name, inline_val)) = parse_go_flag(text) else {
            return false;
        };
        let next_val = |idx: &mut usize| -> Option<&str> {
            if let Some(v) = inline_val {
                *idx += 1;
                Some(v)
            } else {
                let v = args.get(*idx + 1)?.raw.as_str();
                *idx += 2;
                Some(v)
            }
        };
        match name {
            "v" | "short" | "race" | "json" | "failfast" | "cover" => {
                if inline_val.is_some_and(|v| !matches!(v, "true" | "false")) {
                    return false;
                }
                i += 1;
            }
            "run" | "skip" => {
                let Some(val) = next_val(&mut i) else {
                    return false;
                };
                if val.is_empty() {
                    return false;
                }
            }
            "count" | "parallel" | "p" => {
                let Some(val) = next_val(&mut i) else {
                    return false;
                };
                if !is_ascii_digits(val) {
                    return false;
                }
            }
            "timeout" => {
                let Some(val) = next_val(&mut i) else {
                    return false;
                };
                if val.is_empty() || !val.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.') {
                    return false;
                }
            }
            "tags" => {
                let Some(val) = next_val(&mut i) else {
                    return false;
                };
                if !is_safe_go_tags(val) {
                    return false;
                }
            }
            "mod" => {
                let Some(val) = next_val(&mut i) else {
                    return false;
                };
                if val != "readonly" {
                    return false;
                }
            }
            "vet" => {
                let Some(val) = next_val(&mut i) else {
                    return false;
                };
                if val != "off" {
                    return false;
                }
            }
            _ => return false,
        }
    }
    true
}

fn validate_go_vet_args(args: &[SimpleWord]) -> bool {
    let mut i = 0;
    while i < args.len() {
        let text = args[i].raw.as_str();
        if !text.starts_with('-') {
            if !is_safe_go_pkg_pattern(text) {
                return false;
            }
            i += 1;
            continue;
        }
        let Some((name, inline_val)) = parse_go_flag(text) else {
            return false;
        };
        let next_val = |idx: &mut usize| -> Option<&str> {
            if let Some(v) = inline_val {
                *idx += 1;
                Some(v)
            } else {
                let v = args.get(*idx + 1)?.raw.as_str();
                *idx += 2;
                Some(v)
            }
        };
        match name {
            "v" | "json" => {
                if inline_val.is_some_and(|v| !matches!(v, "true" | "false")) {
                    return false;
                }
                i += 1;
            }
            "tags" => {
                let Some(val) = next_val(&mut i) else {
                    return false;
                };
                if !is_safe_go_tags(val) {
                    return false;
                }
            }
            "mod" => {
                let Some(val) = next_val(&mut i) else {
                    return false;
                };
                if val != "readonly" {
                    return false;
                }
            }
            _ => return false,
        }
    }
    true
}

fn validate_go_list_args(args: &[SimpleWord]) -> bool {
    let mut i = 0;
    while i < args.len() {
        let text = args[i].raw.as_str();
        if !text.starts_with('-') {
            if !is_safe_go_pkg_pattern(text) {
                return false;
            }
            i += 1;
            continue;
        }
        let Some((name, inline_val)) = parse_go_flag(text) else {
            return false;
        };
        let next_val = |idx: &mut usize| -> Option<&str> {
            if let Some(v) = inline_val {
                *idx += 1;
                Some(v)
            } else {
                let v = args.get(*idx + 1)?.raw.as_str();
                *idx += 2;
                Some(v)
            }
        };
        match name {
            "json" | "m" | "e" | "deps" | "find" | "versions" => {
                if inline_val.is_some_and(|v| !matches!(v, "true" | "false")) {
                    return false;
                }
                i += 1;
            }
            "f" => {
                let Some(val) = next_val(&mut i) else {
                    return false;
                };
                if val.is_empty() {
                    return false;
                }
            }
            "tags" => {
                let Some(val) = next_val(&mut i) else {
                    return false;
                };
                if !is_safe_go_tags(val) {
                    return false;
                }
            }
            "mod" => {
                let Some(val) = next_val(&mut i) else {
                    return false;
                };
                if val != "readonly" {
                    return false;
                }
            }
            _ => return false,
        }
    }
    true
}

fn validate_cargo_check_args(args: &[SimpleWord]) -> bool {
    let Some((sub, rest)) = args.split_first() else {
        return false;
    };
    if sub.raw == "--version" || sub.raw == "-V" {
        return rest.is_empty();
    }
    if !sub.is_plain_literal() {
        return false;
    }
    match sub.raw.as_str() {
        "metadata" => validate_cargo_metadata_args(rest),
        "fmt" => validate_cargo_fmt_args(rest),
        "check" | "clippy" | "test" => validate_cargo_build_check_args(sub.raw.as_str(), rest),
        _ => false,
    }
}

fn validate_cargo_metadata_args(args: &[SimpleWord]) -> bool {
    let mut i = 0;
    while i < args.len() {
        let text = args[i].raw.as_str();
        match text {
            "--no-deps" | "--offline" | "--locked" | "--frozen" | "-q" | "--quiet"
            | "--format-version=1" => {
                i += 1;
            }
            "--format-version" => {
                if args.get(i + 1).map(|w| w.raw.as_str()) != Some("1") {
                    return false;
                }
                i += 2;
            }
            "--filter-platform" => {
                let Some(val) = args.get(i + 1) else {
                    return false;
                };
                if !is_safe_ident(&val.raw) {
                    return false;
                }
                i += 2;
            }
            _ if text
                .strip_prefix("--filter-platform=")
                .is_some_and(is_safe_ident) =>
            {
                i += 1;
            }
            _ => return false,
        }
    }
    true
}

fn validate_cargo_fmt_args(args: &[SimpleWord]) -> bool {
    let mut saw_check = false;
    let mut after_sep = false;
    let mut i = 0;
    while i < args.len() {
        let text = args[i].raw.as_str();
        if text == "--" {
            if after_sep {
                return false;
            }
            after_sep = true;
            i += 1;
            continue;
        }
        if after_sep {
            match text {
                "--check" => {
                    saw_check = true;
                    i += 1;
                }
                "-l" | "--files-with-diff" | "--color=auto" | "--color=always"
                | "--color=never" => {
                    i += 1;
                }
                "--color" => {
                    if !args
                        .get(i + 1)
                        .is_some_and(|w| matches!(w.raw.as_str(), "auto" | "always" | "never"))
                    {
                        return false;
                    }
                    i += 2;
                }
                _ => return false,
            }
            continue;
        }
        match text {
            "--check" => {
                saw_check = true;
                i += 1;
            }
            "--all" | "-q" | "--quiet" | "-v" | "--verbose" => {
                i += 1;
            }
            "-p" | "--package" => {
                let Some(val) = args.get(i + 1) else {
                    return false;
                };
                if !is_safe_ident(&val.raw) {
                    return false;
                }
                i += 2;
            }
            "--message-format" => {
                let Some(val) = args.get(i + 1) else {
                    return false;
                };
                if !matches!(val.raw.as_str(), "short" | "human" | "json") {
                    return false;
                }
                i += 2;
            }
            _ if text.strip_prefix("--package=").is_some_and(is_safe_ident)
                || matches!(
                    text,
                    "--message-format=short" | "--message-format=human" | "--message-format=json"
                ) =>
            {
                i += 1;
            }
            _ => return false,
        }
    }
    saw_check
}

fn is_valid_cargo_message_format(val: &str) -> bool {
    matches!(
        val,
        "short"
            | "human"
            | "json"
            | "json-diagnostic-short"
            | "json-diagnostic-rendered-ansi"
            | "json-render-diagnostics"
    )
}

fn validate_cargo_build_check_args(sub: &str, args: &[SimpleWord]) -> bool {
    let split_pos = args.iter().position(|w| w.raw == "--");
    let (before, after) = match split_pos {
        Some(pos) => (&args[..pos], Some(&args[pos + 1..])),
        None => (args, None),
    };
    if !validate_cargo_before_sep(sub, before) {
        return false;
    }
    match (sub, after) {
        (_, None) => true,
        ("clippy", Some(tail)) => validate_cargo_clippy_tail(tail),
        ("test", Some(tail)) => validate_cargo_test_tail(tail),
        _ => false,
    }
}

fn validate_cargo_before_sep(sub: &str, before: &[SimpleWord]) -> bool {
    let mut i = 0;
    while i < before.len() {
        let text = before[i].raw.as_str();
        if !text.starts_with('-') {
            if sub == "test" && is_safe_ident(text) {
                i += 1;
                continue;
            }
            return false;
        }
        match text {
            "--workspace"
            | "--all-targets"
            | "--lib"
            | "--bins"
            | "--tests"
            | "--benches"
            | "--examples"
            | "--all-features"
            | "--no-default-features"
            | "--offline"
            | "--locked"
            | "--frozen"
            | "-q"
            | "--quiet"
            | "-v"
            | "--verbose"
            | "--release" => {
                i += 1;
            }
            "--no-run" | "--doc" if sub == "test" => {
                i += 1;
            }
            "-p" | "--package" | "--bin" | "--test" | "--example" | "--bench" => {
                let Some(val) = before.get(i + 1) else {
                    return false;
                };
                if !is_safe_ident(&val.raw) {
                    return false;
                }
                i += 2;
            }
            "-F" | "--features" => {
                let Some(val) = before.get(i + 1) else {
                    return false;
                };
                if !is_safe_feature_list(&val.raw) {
                    return false;
                }
                i += 2;
            }
            "-j" | "--jobs" => {
                let Some(val) = before.get(i + 1) else {
                    return false;
                };
                if !is_ascii_digits(&val.raw) {
                    return false;
                }
                i += 2;
            }
            "--message-format" => {
                let Some(val) = before.get(i + 1) else {
                    return false;
                };
                if !is_valid_cargo_message_format(&val.raw) {
                    return false;
                }
                i += 2;
            }
            "--color" => {
                let Some(val) = before.get(i + 1) else {
                    return false;
                };
                if !matches!(val.raw.as_str(), "auto" | "always" | "never") {
                    return false;
                }
                i += 2;
            }
            _ if text.strip_prefix("--package=").is_some_and(is_safe_ident)
                || text.strip_prefix("--bin=").is_some_and(is_safe_ident)
                || text.strip_prefix("--test=").is_some_and(is_safe_ident)
                || text.strip_prefix("--example=").is_some_and(is_safe_ident)
                || text.strip_prefix("--bench=").is_some_and(is_safe_ident)
                || text
                    .strip_prefix("--features=")
                    .is_some_and(is_safe_feature_list)
                || text.strip_prefix("--jobs=").is_some_and(is_ascii_digits)
                || text
                    .strip_prefix("--message-format=")
                    .is_some_and(is_valid_cargo_message_format)
                || matches!(text, "--color=auto" | "--color=always" | "--color=never") =>
            {
                i += 1;
            }
            _ => return false,
        }
    }
    true
}

fn validate_cargo_clippy_tail(tail: &[SimpleWord]) -> bool {
    let mut i = 0;
    while i < tail.len() {
        let text = tail[i].raw.as_str();
        if matches!(
            text,
            "-D" | "-W" | "-A" | "-F" | "--deny" | "--warn" | "--allow" | "--forbid"
        ) {
            let Some(lint) = tail.get(i + 1) else {
                return false;
            };
            if !is_safe_ident(&lint.raw) {
                return false;
            }
            i += 2;
            continue;
        }
        let inline_lint = text
            .strip_prefix("-D")
            .or_else(|| text.strip_prefix("-W"))
            .or_else(|| text.strip_prefix("-A"))
            .or_else(|| text.strip_prefix("-F"))
            .or_else(|| text.strip_prefix("--deny="))
            .or_else(|| text.strip_prefix("--warn="))
            .or_else(|| text.strip_prefix("--allow="))
            .or_else(|| text.strip_prefix("--forbid="));
        if inline_lint.is_some_and(is_safe_ident) {
            i += 1;
            continue;
        }
        return false;
    }
    true
}

fn validate_cargo_test_tail(tail: &[SimpleWord]) -> bool {
    let mut i = 0;
    while i < tail.len() {
        let text = tail[i].raw.as_str();
        if !text.starts_with('-') {
            if !is_safe_ident(text) {
                return false;
            }
            i += 1;
            continue;
        }
        match text {
            "--nocapture" | "--show-output" | "--ignored" | "--include-ignored" | "--exact"
            | "--list" | "-q" | "--quiet" | "--color=auto" | "--color=always" | "--color=never" => {
                i += 1;
            }
            "--test-threads" => {
                let Some(val) = tail.get(i + 1) else {
                    return false;
                };
                if !is_ascii_digits(&val.raw) {
                    return false;
                }
                i += 2;
            }
            "--color" => {
                let Some(val) = tail.get(i + 1) else {
                    return false;
                };
                if !matches!(val.raw.as_str(), "auto" | "always" | "never") {
                    return false;
                }
                i += 2;
            }
            _ if text
                .strip_prefix("--test-threads=")
                .is_some_and(is_ascii_digits) =>
            {
                i += 1;
            }
            _ => return false,
        }
    }
    true
}

fn is_certified_readonly_git(args: &[SimpleWord]) -> bool {
    let mut idx = 0;
    while idx < args.len() && SAFE_GIT_GLOBALS.contains(&args[idx].raw.as_str()) {
        idx += 1;
    }
    let Some(sub) = args.get(idx) else {
        return false;
    };
    if !sub.is_plain_literal() {
        return false;
    }
    let rest = &args[idx + 1..];
    match sub.raw.as_str() {
        "status" => validate_git_status_args(rest),
        "diff" => validate_git_diff_args(rest),
        "merge-base" => validate_git_merge_base_args(rest),
        "log" => validate_git_log_args(rest),
        "show" => validate_git_show_args(rest),
        "rev-parse" => validate_git_rev_parse_args(rest),
        "rev-list" => validate_git_rev_list_args(rest),
        "show-ref" => validate_git_show_ref_args(rest),
        "for-each-ref" => validate_git_for_each_ref_args(rest),
        "ls-files" => validate_git_ls_files_args(rest),
        "ls-tree" => validate_git_ls_tree_args(rest),
        "grep" => validate_git_grep_args(rest),
        "cat-file" => validate_git_cat_file_args(rest),
        "check-ignore" => validate_git_check_ignore_args(rest),
        "check-attr" => validate_git_check_attr_args(rest),
        _ => false,
    }
}

fn validate_git_status_args(args: &[SimpleWord]) -> bool {
    let mut after_sep = false;
    for arg in args {
        let text = arg.raw.as_str();
        if after_sep {
            if !is_safe_repo_path(text) {
                return false;
            }
            continue;
        }
        if text == "--" {
            after_sep = true;
            continue;
        }
        if !text.starts_with('-') {
            if !is_safe_repo_path(text) {
                return false;
            }
            continue;
        }
        if !matches!(
            text,
            "-s" | "--short"
                | "-b"
                | "--branch"
                | "--porcelain"
                | "--porcelain=v1"
                | "--porcelain=v2"
                | "-u"
                | "-uno"
                | "-unormal"
                | "-uall"
                | "--untracked-files"
                | "--untracked-files=no"
                | "--untracked-files=normal"
                | "--untracked-files=all"
                | "--ignored"
                | "--no-ahead-behind"
                | "--ahead-behind"
        ) {
            return false;
        }
    }
    true
}

fn validate_git_diff_args(args: &[SimpleWord]) -> bool {
    let mut after_sep = false;
    for arg in args {
        let text = arg.raw.as_str();
        if after_sep {
            if !is_safe_repo_path(text) {
                return false;
            }
            continue;
        }
        if text == "--" {
            after_sep = true;
            continue;
        }
        if !text.starts_with('-') {
            if !is_safe_git_rev_or_path(text) {
                return false;
            }
            continue;
        }
        let ok = matches!(
            text,
            "--stat"
                | "--numstat"
                | "--shortstat"
                | "--name-only"
                | "--name-status"
                | "--cached"
                | "--staged"
                | "--check"
                | "--quiet"
                | "-q"
                | "--exit-code"
                | "--no-ext-diff"
                | "--no-textconv"
                | "--no-color"
                | "--color=never"
                | "--color=always"
                | "--color=auto"
                | "-b"
                | "-w"
                | "--ignore-space-change"
                | "--ignore-all-space"
        ) || text.strip_prefix("-U").is_some_and(is_ascii_digits)
            || text.strip_prefix("--unified=").is_some_and(is_ascii_digits);
        if !ok {
            return false;
        }
    }
    true
}

fn validate_git_merge_base_args(args: &[SimpleWord]) -> bool {
    for arg in args {
        let text = arg.raw.as_str();
        if text.starts_with('-') {
            if !matches!(
                text,
                "--is-ancestor" | "--fork-point" | "--all" | "--octopus" | "--independent"
            ) {
                return false;
            }
        } else if !is_safe_git_rev_or_path(text) {
            return false;
        }
    }
    true
}

fn validate_git_log_args(args: &[SimpleWord]) -> bool {
    let mut i = 0;
    let mut after_sep = false;
    while i < args.len() {
        let text = args[i].raw.as_str();
        if after_sep {
            if !is_safe_repo_path(text) {
                return false;
            }
            i += 1;
            continue;
        }
        if text == "--" {
            after_sep = true;
            i += 1;
            continue;
        }
        if !text.starts_with('-') {
            if !is_safe_git_rev_or_path(text) {
                return false;
            }
            i += 1;
            continue;
        }
        if matches!(text, "-n" | "--max-count") {
            let Some(val) = args.get(i + 1) else {
                return false;
            };
            if !is_ascii_digits(&val.raw) {
                return false;
            }
            i += 2;
            continue;
        }
        let ok = matches!(
            text,
            "--oneline"
                | "--stat"
                | "--name-only"
                | "--name-status"
                | "--no-merges"
                | "--merges"
                | "--first-parent"
                | "--graph"
                | "--decorate"
                | "--no-decorate"
                | "--all"
                | "--reverse"
                | "--no-ext-diff"
                | "--no-textconv"
        ) || (text.len() > 1 && is_ascii_digits(&text[1..]))
            || text.strip_prefix("-n").is_some_and(is_ascii_digits)
            || text
                .strip_prefix("--max-count=")
                .is_some_and(is_ascii_digits)
            || text.starts_with("--format=")
            || text.starts_with("--pretty=");
        if !ok {
            return false;
        }
        i += 1;
    }
    true
}

fn validate_git_show_args(args: &[SimpleWord]) -> bool {
    let mut after_sep = false;
    for arg in args {
        let text = arg.raw.as_str();
        if after_sep {
            if !is_safe_repo_path(text) {
                return false;
            }
            continue;
        }
        if text == "--" {
            after_sep = true;
            continue;
        }
        if !text.starts_with('-') {
            if !is_safe_git_rev_or_path(text) {
                return false;
            }
            continue;
        }
        let ok = matches!(
            text,
            "--stat"
                | "--name-only"
                | "--name-status"
                | "--oneline"
                | "--no-patch"
                | "-s"
                | "--check"
                | "--quiet"
                | "-q"
                | "--no-ext-diff"
                | "--no-textconv"
        ) || text.starts_with("--format=")
            || text.starts_with("--pretty=");
        if !ok {
            return false;
        }
    }
    true
}

fn validate_git_rev_parse_args(args: &[SimpleWord]) -> bool {
    for arg in args {
        let text = arg.raw.as_str();
        if !text.starts_with('-') {
            if !is_safe_git_rev_or_path(text) {
                return false;
            }
            continue;
        }
        let ok = matches!(
            text,
            "--verify"
                | "-q"
                | "--quiet"
                | "--short"
                | "--abbrev-ref"
                | "--symbolic-full-name"
                | "--show-toplevel"
                | "--show-prefix"
                | "--git-dir"
                | "--git-common-dir"
                | "--is-inside-work-tree"
                | "--is-shallow-repository"
                | "--is-bare-repository"
        ) || text.strip_prefix("--short=").is_some_and(is_ascii_digits);
        if !ok {
            return false;
        }
    }
    true
}

fn validate_git_rev_list_args(args: &[SimpleWord]) -> bool {
    let mut i = 0;
    let mut after_sep = false;
    while i < args.len() {
        let text = args[i].raw.as_str();
        if after_sep {
            if !is_safe_repo_path(text) {
                return false;
            }
            i += 1;
            continue;
        }
        if text == "--" {
            after_sep = true;
            i += 1;
            continue;
        }
        if !text.starts_with('-') {
            if !is_safe_git_rev_or_path(text) {
                return false;
            }
            i += 1;
            continue;
        }
        if matches!(text, "-n" | "--max-count") {
            let Some(val) = args.get(i + 1) else {
                return false;
            };
            if !is_ascii_digits(&val.raw) {
                return false;
            }
            i += 2;
            continue;
        }
        let ok = matches!(
            text,
            "--count"
                | "--first-parent"
                | "--merges"
                | "--no-merges"
                | "--reverse"
                | "--left-right"
        ) || text.strip_prefix("-n").is_some_and(is_ascii_digits)
            || text
                .strip_prefix("--max-count=")
                .is_some_and(is_ascii_digits);
        if !ok {
            return false;
        }
        i += 1;
    }
    true
}

fn validate_git_show_ref_args(args: &[SimpleWord]) -> bool {
    for arg in args {
        let text = arg.raw.as_str();
        if !text.starts_with('-') {
            if !is_safe_git_rev_or_path(text) {
                return false;
            }
            continue;
        }
        let ok = matches!(
            text,
            "--verify"
                | "-q"
                | "--quiet"
                | "--heads"
                | "--tags"
                | "--hash"
                | "-s"
                | "--abbrev"
                | "--exists"
        ) || text.strip_prefix("--hash=").is_some_and(is_ascii_digits);
        if !ok {
            return false;
        }
    }
    true
}

fn validate_git_for_each_ref_args(args: &[SimpleWord]) -> bool {
    for arg in args {
        let text = arg.raw.as_str();
        if !text.starts_with('-') {
            if !is_safe_git_rev_or_path(text) {
                return false;
            }
            continue;
        }
        let ok = text.starts_with("--format=")
            || text.starts_with("--sort=")
            || text.strip_prefix("--count=").is_some_and(is_ascii_digits);
        if !ok {
            return false;
        }
    }
    true
}

fn validate_git_ls_files_args(args: &[SimpleWord]) -> bool {
    let mut after_sep = false;
    for arg in args {
        let text = arg.raw.as_str();
        if after_sep {
            if !is_safe_repo_path(text) {
                return false;
            }
            continue;
        }
        if text == "--" {
            after_sep = true;
            continue;
        }
        if !text.starts_with('-') {
            if !is_safe_repo_path(text) {
                return false;
            }
            continue;
        }
        let ok = is_short_cluster(text, "comdis")
            || matches!(
                text,
                "--cached"
                    | "--others"
                    | "--modified"
                    | "--deleted"
                    | "--ignored"
                    | "--exclude-standard"
                    | "--error-unmatch"
                    | "--stage"
            );
        if !ok {
            return false;
        }
    }
    true
}

fn validate_git_ls_tree_args(args: &[SimpleWord]) -> bool {
    let mut after_sep = false;
    for arg in args {
        let text = arg.raw.as_str();
        if after_sep {
            if !is_safe_repo_path(text) {
                return false;
            }
            continue;
        }
        if text == "--" {
            after_sep = true;
            continue;
        }
        if !text.starts_with('-') {
            if !is_safe_git_rev_or_path(text) {
                return false;
            }
            continue;
        }
        let ok = is_short_cluster(text, "rdtl")
            || matches!(
                text,
                "--name-only" | "--name-status" | "--full-tree" | "--full-name" | "--long"
            );
        if !ok {
            return false;
        }
    }
    true
}

fn validate_git_grep_args(args: &[SimpleWord]) -> bool {
    let mut i = 0;
    let mut after_sep = false;
    let mut saw_pattern = false;
    while i < args.len() {
        let text = args[i].raw.as_str();
        if after_sep {
            if !is_safe_repo_path(text) {
                return false;
            }
            i += 1;
            continue;
        }
        if text == "--" {
            after_sep = true;
            i += 1;
            continue;
        }
        if !text.starts_with('-') {
            if !saw_pattern {
                saw_pattern = true;
            } else if !is_safe_repo_path(text) {
                return false;
            }
            i += 1;
            continue;
        }
        if text == "-e" {
            if i + 1 >= args.len() {
                return false;
            }
            saw_pattern = true;
            i += 2;
            continue;
        }
        if text.starts_with("-e") && text.len() > 2 {
            saw_pattern = true;
            i += 1;
            continue;
        }
        // Deliberately excludes `-f`/`--file`, `-O`/`--open-files-in-pager`, `--no-index`.
        let ok = is_short_cluster(text, "nlLciFEPwqI")
            || matches!(
                text,
                "--line-number"
                    | "--files-with-matches"
                    | "--files-without-match"
                    | "--count"
                    | "--ignore-case"
                    | "--fixed-strings"
                    | "--extended-regexp"
                    | "--perl-regexp"
                    | "--word-regexp"
                    | "--quiet"
                    | "--no-color"
                    | "--color=never"
                    | "--color=always"
                    | "--color=auto"
            );
        if !ok {
            return false;
        }
        i += 1;
    }
    true
}

fn validate_git_cat_file_args(args: &[SimpleWord]) -> bool {
    args.len() == 2
        && matches!(args[0].raw.as_str(), "-e" | "-t" | "-s" | "-p")
        && is_safe_git_rev_or_path(&args[1].raw)
}

fn validate_git_check_ignore_args(args: &[SimpleWord]) -> bool {
    let mut after_sep = false;
    for arg in args {
        let text = arg.raw.as_str();
        if after_sep {
            if !is_safe_repo_path(text) {
                return false;
            }
            continue;
        }
        if text == "--" {
            after_sep = true;
            continue;
        }
        if !text.starts_with('-') {
            if !is_safe_repo_path(text) {
                return false;
            }
            continue;
        }
        // Deliberately excludes `--stdin`.
        if !matches!(
            text,
            "-q" | "--quiet" | "-v" | "--verbose" | "-n" | "--non-matching"
        ) {
            return false;
        }
    }
    true
}

fn validate_git_check_attr_args(args: &[SimpleWord]) -> bool {
    let mut after_sep = false;
    for arg in args {
        let text = arg.raw.as_str();
        if after_sep {
            if !is_safe_repo_path(text) {
                return false;
            }
            continue;
        }
        if text == "--" {
            after_sep = true;
            continue;
        }
        if !text.starts_with('-') {
            if !is_safe_repo_path(text) {
                return false;
            }
            continue;
        }
        // Deliberately excludes `--stdin`.
        if !matches!(text, "-a" | "--all") {
            return false;
        }
    }
    true
}

fn push_chain_segment(
    segments: &mut Vec<(Option<ChainSep>, String)>,
    cur: &mut String,
    sep: Option<ChainSep>,
) -> Option<()> {
    let seg = cur.trim_matches([' ', '\t']).to_string();
    if seg.is_empty() {
        return None;
    }
    segments.push((sep, seg));
    cur.clear();
    Some(())
}

/// Split a single-line command into segments separated by unquoted `;`, `&&`,
/// `||`, or `|`, recording the separator immediately preceding each segment.
/// Refuses redirections (`>`, `<`), background `&`, subshells outside `$(...)`,
/// and unbalanced quotes or substitutions.
fn split_simple_chain_with_seps(raw: &str) -> Option<Vec<(Option<ChainSep>, String)>> {
    let chars: Vec<char> = raw.chars().collect();
    let mut segments = Vec::new();
    let mut cur = String::new();
    let mut pending_sep: Option<ChainSep> = None;
    let mut in_single = false;
    let mut in_double = false;
    let mut sub_depth = 0usize;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if in_single {
            cur.push(c);
            in_single = c != '\'';
            i += 1;
            continue;
        }
        if c == '$' && chars.get(i + 1) == Some(&'(') {
            if sub_depth > 0 || chars.get(i + 2) == Some(&'(') {
                return None;
            }
            sub_depth += 1;
            cur.push_str("$(");
            i += 2;
            continue;
        }
        if sub_depth > 0 {
            if c == ')' {
                sub_depth -= 1;
            } else if matches!(c, '(' | '>' | '<' | ';' | '|' | '&' | '`') {
                return None;
            }
            cur.push(c);
            i += 1;
            continue;
        }
        if in_double {
            if c == '\\' {
                return None;
            }
            cur.push(c);
            in_double = c != '"';
            i += 1;
            continue;
        }
        match c {
            '\'' => {
                in_single = true;
                cur.push(c);
                i += 1;
            }
            '"' => {
                in_double = true;
                cur.push(c);
                i += 1;
            }
            '>' | '<' | '(' | ')' | '{' | '}' | '`' | '\\' => return None,
            ';' => {
                if matches!(chars.get(i + 1), Some(';' | '&' | '|')) {
                    return None;
                }
                push_chain_segment(&mut segments, &mut cur, pending_sep)?;
                pending_sep = Some(ChainSep::Semi);
                i += 1;
            }
            '&' => {
                if chars.get(i + 1) != Some(&'&')
                    || matches!(chars.get(i + 2), Some('&' | '|' | ';'))
                {
                    return None;
                }
                push_chain_segment(&mut segments, &mut cur, pending_sep)?;
                pending_sep = Some(ChainSep::And);
                i += 2;
            }
            '|' => {
                let (advance, kind) = if chars.get(i + 1) == Some(&'|') {
                    (2, ChainSep::Or)
                } else {
                    (1, ChainSep::Pipe)
                };
                if matches!(chars.get(i + advance), Some('&' | '|' | ';')) {
                    return None;
                }
                push_chain_segment(&mut segments, &mut cur, pending_sep)?;
                pending_sep = Some(kind);
                i += advance;
            }
            _ => {
                cur.push(c);
                i += 1;
            }
        }
    }
    if in_single || in_double || sub_depth > 0 {
        return None;
    }
    push_chain_segment(&mut segments, &mut cur, pending_sep)?;
    Some(segments)
}

/// Lex one simple command segment into [`SimpleWord`]s, tracking both `$`
/// expansions and unquoted shell glob/tilde/brace/equals expansions.
fn lex_simple_words(segment: &str) -> Option<Vec<SimpleWord>> {
    let chars: Vec<char> = segment.chars().collect();
    let mut words = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        while i < chars.len() && matches!(chars[i], ' ' | '\t') {
            i += 1;
        }
        if i >= chars.len() {
            break;
        }
        let (word, next) = lex_one_word(&chars, i)?;
        words.push(word);
        i = next;
    }
    Some(words)
}

fn lex_one_word(chars: &[char], mut i: usize) -> Option<(SimpleWord, usize)> {
    let mut raw = String::new();
    let mut quoted = false;
    let mut has_expansion = false;
    let mut has_unquoted_glob_or_tilde = false;
    let mut sub_and_suffix: Option<(String, String)> = None;
    let mut sub_count = 0usize;
    while i < chars.len() && !matches!(chars[i], ' ' | '\t') {
        match chars[i] {
            '\'' => {
                quoted = true;
                i += 1;
                while i < chars.len() && chars[i] != '\'' {
                    raw.push(chars[i]);
                    i += 1;
                }
                if i >= chars.len() {
                    return None;
                }
                i += 1;
            }
            '"' => {
                quoted = true;
                i = lex_double_quoted(
                    chars,
                    i + 1,
                    &mut raw,
                    &mut has_expansion,
                    &mut sub_and_suffix,
                    &mut sub_count,
                )?;
            }
            '$' if chars.get(i + 1) == Some(&'(') => {
                let (inner, next) = read_simple_sub(chars, i + 2)?;
                has_expansion = true;
                sub_count += 1;
                sub_and_suffix = if sub_count == 1 && raw.is_empty() {
                    Some((inner, String::new()))
                } else {
                    None
                };
                i = next;
            }
            '$' if chars.get(i + 1) == Some(&'?') => {
                has_expansion = true;
                raw.push_str("$?");
                if let Some((_, suffix)) = &mut sub_and_suffix {
                    suffix.push_str("$?");
                }
                i += 2;
            }
            c => {
                if c == '$' {
                    has_expansion = true;
                }
                if matches!(
                    c,
                    '*' | '?' | '[' | ']' | '~' | '^' | '{' | '}' | '(' | ')' | '`' | '\\'
                ) || (c == '=' && raw.is_empty() && !quoted)
                {
                    has_unquoted_glob_or_tilde = true;
                }
                if let Some((_, suffix)) = &mut sub_and_suffix {
                    suffix.push(c);
                }
                raw.push(c);
                i += 1;
            }
        }
    }
    Some((
        SimpleWord {
            raw,
            quoted,
            has_expansion,
            has_unquoted_glob_or_tilde,
            sub_and_suffix,
        },
        i,
    ))
}

fn lex_double_quoted(
    chars: &[char],
    mut i: usize,
    raw: &mut String,
    has_expansion: &mut bool,
    sub_and_suffix: &mut Option<(String, String)>,
    sub_count: &mut usize,
) -> Option<usize> {
    while i < chars.len() && chars[i] != '"' {
        if chars[i] == '$' && chars.get(i + 1) == Some(&'(') {
            let (inner, next) = read_simple_sub(chars, i + 2)?;
            *has_expansion = true;
            *sub_count += 1;
            *sub_and_suffix = if *sub_count == 1 && raw.is_empty() {
                Some((inner, String::new()))
            } else {
                None
            };
            i = next;
        } else {
            if chars[i] == '$' {
                *has_expansion = true;
            }
            if let Some((_, suffix)) = sub_and_suffix {
                suffix.push(chars[i]);
            }
            raw.push(chars[i]);
            i += 1;
        }
    }
    if i >= chars.len() {
        return None;
    }
    Some(i + 1)
}

fn read_simple_sub(chars: &[char], start: usize) -> Option<(String, usize)> {
    let mut inner = String::new();
    let mut i = start;
    while i < chars.len() && chars[i] != ')' {
        if matches!(chars[i], '(' | '$' | '`' | '>' | '<' | ';' | '|' | '&') {
            return None;
        }
        inner.push(chars[i]);
        i += 1;
    }
    if i >= chars.len() || inner.is_empty() {
        return None;
    }
    Some((inner, i + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn h1_go_env_certificate_limits_to_metadata_only_checks() {
        for allowed in [
            r#"ls "$(go env GOMODCACHE)""#,
            "ls $(go env GOMODCACHE)",
            r#"stat "$(go env GOCACHE)""#,
            r#"test -d "$(go env GOMODCACHE)""#,
            r#"[ -d "$(go env GOMODCACHE)" ]"#,
            r#"du -sh "$(go env GOCACHE)""#,
            r#"find "$(go env GOMODCACHE)" -maxdepth 2"#,
            r#"realpath "$(go env GOMODCACHE)""#,
        ] {
            assert!(
                is_certified_go_env_probe(allowed),
                "metadata-only probe should certify: `{allowed}`"
            );
        }

        for rejected in [
            r#"cat "$(go env GOMODCACHE)/README.md""#,
            r#"head -n 5 "$(go env GOMODCACHE)/README.md""#,
            r#"tail -n 5 "$(go env GOMODCACHE)/README.md""#,
            r#"grep foo "$(go env GOMODCACHE)/README.md""#,
            r#"rg foo "$(go env GOMODCACHE)""#,
            r#"wc -l "$(go env GOMODCACHE)/README.md""#,
            r#"file "$(go env GOMODCACHE)/README.md""#,
            r#"shasum "$(go env GOMODCACHE)/README.md""#,
            r#"diff "$(go env GOMODCACHE)/a" Cargo.toml"#,
            r#"du --files0-from="$(go env GOMODCACHE)/list""#,
            r#"du -X "$(go env GOMODCACHE)/exclude" ."#,
            r#"find "$(go env GOMODCACHE)" -files0-from list"#,
            r#"ls "$(go env GOMODCACHE)" *"#,
            r#"ls "$(go env GOMODCACHE)" ~/docs"#,
        ] {
            assert!(
                !is_certified_go_env_probe(rejected),
                "content reader, file-reading flag, or glob must not certify: `{rejected}`"
            );
        }
    }

    #[test]
    fn h2_exit_status_certificate_requires_final_echo_and_allowlisted_grammar() {
        for allowed in [
            "go test ./...; echo exit=$?",
            "go test ./...; echo $?",
            "go test -v -count=1 -mod=readonly ./...; echo exit=$?",
            "go vet ./...; echo exit=$?",
            "go list -json ./...; echo exit=$?",
            "git status --short; echo exit=$?",
            "cargo fmt --all -- --check; echo exit=$?",
            "cargo fmt --check; echo exit=$?",
            "cargo check --workspace --all-targets; echo exit=$?",
            "cargo clippy --workspace --all-targets -- -D warnings; echo exit=$?",
            "cargo test -p codeflow-core --test guard_batch_part2; echo exit=$?",
            "cargo metadata --no-deps --format-version 1; echo exit=$?",
        ] {
            assert!(
                is_certified_exit_status_check(allowed),
                "allowlisted exit-status check should certify: `{allowed}`"
            );
        }

        for rejected in [
            "echo exit=$?; git status --short",
            "go test ./...; echo exit=$?; go vet ./...",
            "echo exit=$?; echo exit=$?",
            "go test ./... | echo exit=$?",
            "go test ./... && echo exit=$?",
            "ls *; echo exit=$?",
            "go test ./pkg*; echo exit=$?",
            "git status src/*.rs; echo exit=$?",
            "cat [a-z]; echo exit=$?",
            "ls ~/docs; echo exit=$?",
            "go test ./...; echo exit=$? *",
            "go test --exec 'sh -c evil' ./...; echo exit=$?",
            "go test --o evil.bin ./...; echo exit=$?",
            "go test -c ./...; echo exit=$?",
            "go test -C /tmp ./...; echo exit=$?",
            "go test -mod=mod ./...; echo exit=$?",
            "go vet -vettool=/bin/sh ./...; echo exit=$?",
            "go list -u ./...; echo exit=$?",
            "go test ../other; echo exit=$?",
            "cargo clippy --fix; echo exit=$?",
            "cargo test --manifest-path /tmp/evil/Cargo.toml; echo exit=$?",
            "cargo test --target-dir /tmp/evil; echo exit=$?",
            "cargo test -Z unstable-options --out-dir /tmp/evil; echo exit=$?",
            "cargo fmt -- --emit files --check; echo exit=$?",
            "cargo fmt --config-path /tmp/evil --check; echo exit=$?",
            "cargo fmt --manifest-path /tmp/evil --check; echo exit=$?",
            "cargo fmt --all; echo exit=$?",
            "cargo metadata --manifest-path /tmp/evil/Cargo.toml; echo exit=$?",
            "git grep -f Cargo.toml foo; echo exit=$?",
            "git diff --output=out.patch; echo exit=$?",
            "rg -z foo src/; echo exit=$?",
            "grep -f Cargo.toml src/lib.rs; echo exit=$?",
            "tail -f Cargo.toml; echo exit=$?",
        ] {
            assert!(
                !is_certified_exit_status_check(rejected),
                "uncertified exit-status check must not certify: `{rejected}`"
            );
        }
    }
}
