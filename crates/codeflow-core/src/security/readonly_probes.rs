//! Fail-closed certification for narrow read-only probes, exit-status checks,
//! and static quoted heredoc commit messages under `security.text_guard` and
//! `security.secret_reads` (`CodeFlow` 4.1.1 guard batch Part 2, item 2457).
//!
//! Each certified shape is parsed directly from the raw command string with a
//! small closed-world grammar (like [`super::prose`]). Any syntax, option,
//! redirection, variable assignment, directory change, shell, or interpreter
//! outside the grammar returns `false`, leaving the strict guard refusals
//! untouched. All independent checks (`git_guard`, `startup`, `saved_state`,
//! `dangerous`, `privilege`, `outward`, `secret_reads`) still run unchanged.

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

/// Read-only inspection programs allowed in certified `$(go env <KEY>)` probes
/// and read-only check commands followed by `echo $?` / `echo exit=$?`.
const READONLY_PROBE_PROGRAMS: &[&str] = &[
    "ls",
    "stat",
    "test",
    "[",
    "du",
    "find",
    "head",
    "tail",
    "cat",
    "wc",
    "file",
    "realpath",
    "readlink",
    "dirname",
    "basename",
    "grep",
    "egrep",
    "fgrep",
    "rg",
    "echo",
    "printf",
    "true",
    "false",
    ":",
    "pwd",
    "cut",
    "tr",
    "diff",
    "cmp",
    "which",
    "shasum",
    "sha256sum",
    "md5",
    "md5sum",
    "cksum",
];

/// Read-only `git` subcommands allowed before `; echo exit=$?` / `; echo $?`.
const READONLY_GIT_SUBCOMMANDS: &[&str] = &[
    "status",
    "diff",
    "merge-base",
    "log",
    "show",
    "rev-parse",
    "rev-list",
    "show-ref",
    "for-each-ref",
    "ls-files",
    "ls-tree",
    "grep",
    "cat-file",
    "check-ignore",
    "check-attr",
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

/// `find` actions that mutate files, write output, run commands, or follow
/// symlinks.
const DISALLOWED_FIND_FLAGS: &[&str] = &[
    "-delete", "-exec", "-execdir", "-ok", "-okdir", "-fprint", "-fprint0", "-fls", "-fprintf",
    "-L", "-H",
];

/// `go test` / `go vet` / `go list` flags that run an external tool or write
/// an output file.
const DISALLOWED_GO_CHECK_FLAGS: &[&str] = &[
    "-exec",
    "-toolexec",
    "-overlay",
    "-o",
    "-cpuprofile",
    "-memprofile",
    "-blockprofile",
    "-mutexprofile",
    "-coverprofile",
    "-trace",
    "-w",
    "-u",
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

/// Returns `true` when `raw` is a certified read-only probe, read-only/check
/// command followed by an exit-status `echo`, or a `git commit` whose `-m`
/// value is a static quoted heredoc `$(cat <<'EOF'\n...\nEOF\n)`.
#[must_use]
pub(crate) fn certifies_text_guard(raw: &str) -> bool {
    is_certified_go_env_probe(raw)
        || is_certified_exit_status_check(raw)
        || is_certified_static_heredoc_commit(raw)
}

/// Returns `true` when `raw` is strictly a read-only inspection line using
/// `$(go env <SAFE_KEY>)` (optionally with a safe, traversal-free relative
/// suffix) and zero writes, redirects, assignments, shells, or interpreters.
#[must_use]
pub(crate) fn is_certified_go_env_probe(raw: &str) -> bool {
    if raw.contains(['\0', '\r', '\n', '`']) {
        return false;
    }
    let Some(segments) = split_simple_chain(raw) else {
        return false;
    };
    if segments.is_empty() {
        return false;
    }
    let mut saw_go_env_sub = false;
    for segment in &segments {
        let Some(words) = lex_simple_words(segment) else {
            return false;
        };
        let Some((program, args)) = words.split_first() else {
            return false;
        };
        if !program.is_plain_literal() {
            return false;
        }
        let prog = program.raw.as_str();
        if prog == "go" {
            if !is_safe_go_env_invocation(args) {
                return false;
            }
            continue;
        }
        if !READONLY_PROBE_PROGRAMS.contains(&prog) {
            return false;
        }
        if !validate_readonly_program_args(prog, args) {
            return false;
        }
        for arg in args {
            match classify_go_env_arg(arg) {
                GoEnvArg::Literal => {}
                GoEnvArg::CertifiedProbe => saw_go_env_sub = true,
                GoEnvArg::Disallowed => return false,
            }
        }
    }
    saw_go_env_sub
}

/// Returns `true` when `raw` is one or more certified read-only/check commands
/// with strictly literal arguments followed by a bare `echo` of `$?` (such as
/// `go test ./...; echo exit=$?` or `git status --short; echo $?`).
#[must_use]
pub(crate) fn is_certified_exit_status_check(raw: &str) -> bool {
    if raw.contains(['\0', '\r', '\n', '`']) || raw.contains("$(") {
        return false;
    }
    let Some(segments) = split_simple_chain(raw) else {
        return false;
    };
    if segments.len() < 2 {
        return false;
    }
    let mut saw_exit_echo = false;
    for segment in &segments {
        let Some(words) = lex_simple_words(segment) else {
            return false;
        };
        let Some((program, args)) = words.split_first() else {
            return false;
        };
        if !program.is_plain_literal() {
            return false;
        }
        let prog = program.raw.as_str();
        if prog == "echo" && args.iter().any(is_exit_status_arg) {
            if !validate_exit_status_echo(args) {
                return false;
            }
            saw_exit_echo = true;
            continue;
        }
        // Every non-echo command must have strictly literal arguments (zero
        // expansions, zero redirects) and be a certified check/read command.
        if !args.iter().all(SimpleWord::is_literal_no_expansion) {
            return false;
        }
        if !is_certified_check_command(prog, args) {
            return false;
        }
    }
    saw_exit_echo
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
    // The first line must end with `git commit ... -m "$(cat <<'DELIM'` (or
    // `<<"DELIM"`), and the remaining lines must end with `DELIM\n)"` (or
    // `DELIM\n)"` followed by no extra commands).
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
    // Check that the remaining text terminates cleanly at `DELIM\n)"` (with no
    // trailing commands, redirections, or extra substitutions).
    let Some(body_and_close) = rest.strip_suffix(")\"") else {
        return false;
    };
    let body_without_nl = body_and_close.strip_suffix('\n').unwrap_or(body_and_close);
    let mut lines: Vec<&str> = body_without_nl.split('\n').collect();
    if lines.pop() != Some(delim) {
        return false;
    }
    // Ensure the delimiter did not appear early (which would end the heredoc
    // before the end of the substitution and leave uninspected shell code).
    if lines.contains(&delim) {
        return false;
    }
    // Now validate the prefix before `"$(cat <<'DELIM'`: it must be a single
    // `git commit` command ending in `-m ` (or `--message `) with only safe
    // literal flags and paths, no chains, no redirects, no other expansions.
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
    if words.len() < 3 || !words.iter().all(SimpleWord::is_literal_no_expansion) {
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
            // An earlier `-m <literal>` is fine as long as its value is literal.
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
        if word == "--" {
            // Remaining words before the trailing `-m` cannot be paths here
            // because `-m` after `--` would be a path, not an option.
            return false;
        }
        return false;
    }
    true
}

/// One lexed word from a simple command segment.
#[derive(Debug, Clone)]
struct SimpleWord {
    raw: String,
    quoted: bool,
    has_expansion: bool,
    /// When the word is `"$(...)"` or `$(...)` with an optional trailing
    /// literal suffix, records `(inner_cmd, suffix)`.
    sub_and_suffix: Option<(String, String)>,
}

impl SimpleWord {
    fn is_plain_literal(&self) -> bool {
        !self.quoted
            && !self.has_expansion
            && !self.raw.is_empty()
            && !self.raw.contains(['=', '*', '?', '[', '{', '~', '(', ')'])
    }

    fn is_literal_no_expansion(&self) -> bool {
        !self.has_expansion && self.sub_and_suffix.is_none() && !self.raw.contains('`')
    }
}

enum GoEnvArg {
    Literal,
    CertifiedProbe,
    Disallowed,
}

fn classify_go_env_arg(word: &SimpleWord) -> GoEnvArg {
    if word.is_literal_no_expansion() {
        return GoEnvArg::Literal;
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
        if segment == ".." {
            return false;
        }
        let lower = segment.to_ascii_lowercase();
        if matches!(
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
        {
            return false;
        }
    }
    true
}

fn validate_readonly_program_args(prog: &str, args: &[SimpleWord]) -> bool {
    match prog {
        "find" => args.iter().all(|arg| {
            let text = arg.raw.as_str();
            !DISALLOWED_FIND_FLAGS.contains(&text)
                && !text.starts_with("-exec")
                && !text.starts_with("-ok")
                && !text.starts_with("-fprint")
        }),
        "rg" => args.iter().all(|arg| {
            let text = arg.raw.as_str();
            !matches!(text, "--pre" | "--pre-glob" | "-f" | "--file")
                && !text.starts_with("--pre=")
                && !text.starts_with("--pre-glob=")
                && !text.starts_with("--file=")
        }),
        "echo" => args
            .first()
            .is_none_or(|first| !first.raw.starts_with('-') || first.raw == "-n"),
        "printf" => args.first().is_some_and(|fmt| {
            fmt.is_literal_no_expansion()
                && !fmt.raw.starts_with('-')
                && safe_printf_format(&fmt.raw)
        }),
        _ => true,
    }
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
    for arg in args {
        if !arg.has_expansion {
            continue;
        }
        if arg.sub_and_suffix.is_some() {
            return false;
        }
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
    true
}

fn is_certified_check_command(prog: &str, args: &[SimpleWord]) -> bool {
    if READONLY_PROBE_PROGRAMS.contains(&prog) {
        return validate_readonly_program_args(prog, args);
    }
    match prog {
        "go" => {
            let Some((sub, rest)) = args.split_first() else {
                return false;
            };
            if !sub.is_plain_literal() {
                return false;
            }
            match sub.raw.as_str() {
                "version" => rest.is_empty(),
                "env" => is_safe_go_env_invocation(args),
                "test" | "vet" | "list" => rest.iter().all(|arg| {
                    let flag = arg.raw.split('=').next().unwrap_or(arg.raw.as_str());
                    !DISALLOWED_GO_CHECK_FLAGS.contains(&flag)
                }),
                _ => false,
            }
        }
        "cargo" => {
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
                "test" | "check" | "clippy" | "metadata" => rest.iter().all(|arg| {
                    let flag = arg.raw.split('=').next().unwrap_or(arg.raw.as_str());
                    flag != "--config"
                }),
                "fmt" => rest.iter().any(|arg| arg.raw == "--check"),
                _ => false,
            }
        }
        "git" => is_certified_readonly_git(args),
        _ => false,
    }
}

fn is_certified_readonly_git(args: &[SimpleWord]) -> bool {
    let mut idx = 0;
    while idx < args.len() && SAFE_GIT_GLOBALS.contains(&args[idx].raw.as_str()) {
        idx += 1;
    }
    let Some(sub) = args.get(idx) else {
        return false;
    };
    if !sub.is_plain_literal() || !READONLY_GIT_SUBCOMMANDS.contains(&sub.raw.as_str()) {
        return false;
    }
    for arg in &args[idx + 1..] {
        let text = arg.raw.as_str();
        let name = text.split('=').next().unwrap_or(text);
        if matches!(
            name,
            "--output"
                | "--ext-diff"
                | "--textconv"
                | "--no-index"
                | "-O"
                | "--open-files-in-pager"
                | "--stdin"
                | "--batch"
                | "--batch-check"
                | "--batch-command"
                | "--batch-all-objects"
                | "--exec-path"
                | "--git-dir"
                | "--work-tree"
                | "--config-env"
                | "-c"
                | "-C"
        ) || (text.starts_with('-') && !text.starts_with("--") && text.contains('O'))
        {
            return false;
        }
    }
    true
}

/// Split a single-line command into segments separated by unquoted `;`, `&&`,
/// `||`, or `|`. Refuses redirections (`>`, `<`), background `&`, subshells
/// outside `$(...)`, and unbalanced quotes or substitutions.
fn split_simple_chain(raw: &str) -> Option<Vec<String>> {
    let chars: Vec<char> = raw.chars().collect();
    let mut segments = Vec::new();
    let mut cur = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut sub_depth = 0usize;
    let mut i = 0;
    let push_seg = |segments: &mut Vec<String>, cur: &mut String| -> Option<()> {
        let seg = cur.trim_matches([' ', '\t']).to_string();
        if seg.is_empty() {
            return None;
        }
        segments.push(seg);
        cur.clear();
        Some(())
    };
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
                push_seg(&mut segments, &mut cur)?;
                i += 1;
            }
            '&' => {
                if chars.get(i + 1) != Some(&'&')
                    || matches!(chars.get(i + 2), Some('&' | '|' | ';'))
                {
                    return None;
                }
                push_seg(&mut segments, &mut cur)?;
                i += 2;
            }
            '|' => {
                let step = if chars.get(i + 1) == Some(&'|') { 2 } else { 1 };
                if matches!(chars.get(i + step), Some('&' | '|' | ';')) {
                    return None;
                }
                push_seg(&mut segments, &mut cur)?;
                i += step;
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
    push_seg(&mut segments, &mut cur)?;
    Some(segments)
}

/// Lex one simple command segment into [`SimpleWord`]s.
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
        let mut raw = String::new();
        let mut quoted = false;
        let mut has_expansion = false;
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
                    i += 1;
                    while i < chars.len() && chars[i] != '"' {
                        if chars[i] == '$' && chars.get(i + 1) == Some(&'(') {
                            let (inner, next) = read_simple_sub(&chars, i + 2)?;
                            has_expansion = true;
                            sub_count += 1;
                            if sub_count == 1 && raw.is_empty() {
                                sub_and_suffix = Some((inner, String::new()));
                            } else {
                                sub_and_suffix = None;
                            }
                            i = next;
                        } else {
                            if chars[i] == '$' {
                                has_expansion = true;
                            }
                            if let Some((_, suffix)) = &mut sub_and_suffix {
                                suffix.push(chars[i]);
                            }
                            raw.push(chars[i]);
                            i += 1;
                        }
                    }
                    if i >= chars.len() {
                        return None;
                    }
                    i += 1;
                }
                '$' if chars.get(i + 1) == Some(&'(') => {
                    let (inner, next) = read_simple_sub(&chars, i + 2)?;
                    has_expansion = true;
                    sub_count += 1;
                    if sub_count == 1 && raw.is_empty() {
                        sub_and_suffix = Some((inner, String::new()));
                    } else {
                        sub_and_suffix = None;
                    }
                    i = next;
                }
                c => {
                    if c == '$' {
                        has_expansion = true;
                    }
                    if let Some((_, suffix)) = &mut sub_and_suffix {
                        suffix.push(c);
                    }
                    raw.push(c);
                    i += 1;
                }
            }
        }
        words.push(SimpleWord {
            raw,
            quoted,
            has_expansion,
            sub_and_suffix,
        });
    }
    Some(words)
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
