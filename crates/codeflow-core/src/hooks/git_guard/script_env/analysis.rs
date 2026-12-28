//! Script-content analysis for `git.policy_authority` (`script_env`):
//!
//! 1. **Literal-string-in-data discrimination (item 2457):** tokenize non-shell
//!    scripts (Python, Perl, Ruby, JavaScript) and detect actual environment
//!    variable writes/exports, shell-execution sinks, and env-setting argument
//!    vectors rather than flagging mere string-literal, comment, denylist, or
//!    direct-argv data mentions.
//! 2. **Isolated-test `GIT_CONFIG_GLOBAL` validation (item 2457):** allow
//!    `GIT_CONFIG_GLOBAL` overrides (alongside `GIT_CONFIG_NOSYSTEM`) ONLY
//!    inside genuine test files where the analyzer can prove both temporary
//!    path provenance (null or derived directly from a test-created temporary
//!    directory with no parent traversal) and that the override is bound to an
//!    isolated temporary-repository `git` operation.

pub(crate) mod joined;

use std::collections::{HashMap, HashSet};
use std::path::Path;

use super::{
    assignment, basename, command_argv, expand_shell_commands, git_config_envs_in_segment,
    git_config_var_assignment, is_git_config_var, is_prefix_launcher, is_shell, shell_tokens,
    skip_launcher_options, strip_launchers, strip_reserved_words,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NonShellLang {
    Python,
    Perl,
    Ruby,
    JavaScript,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum NsToken {
    Ident(String),
    Str {
        value: String,
        is_fstring: bool,
        is_backtick: bool,
    },
    Punct(char),
    FatArrow,
    DoubleEq,
    NotEq,
    Cmp,
    PipeEq,
    ColonEq,
    /// `<<`, which appends in Ruby.
    Append,
    Newline,
}

/// Where an extracted non-shell `GIT_CONFIG*` override lives so isolated-test
/// analysis can verify the override is bound to isolated temporary-repo `git`
/// operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum OverrideOrigin {
    /// Process-wide environment mutation (`os.environ[...] = ...`,
    /// `os.putenv(...)`, `monkeypatch.setenv(...)`, `process.env.* = ...`,
    /// `ENV[...] = ...`, `$ENV{...} = ...`).
    ProcessWide,
    /// Local mapping binding (`env = {...}`, `env["GIT_CONFIG_GLOBAL"] = ...`,
    /// `env.update(...)`).
    LocalBinding(String),
    /// Mapping returned from a helper function (`def _git_env(...): return {...}`).
    HelperReturn(String),
    /// Inline env dict or exec-sink shell/env override on the call whose `(`
    /// is at the recorded token index.
    ExecCall(usize),
    /// Any other unlinked or ambiguous location (fails closed for isolated tests).
    Unbound,
}

#[derive(Debug, Clone)]
pub(super) struct EnvOverride {
    pub(super) var: String,
    pub(super) value_tokens: Vec<NsToken>,
    pub(super) raw_shell_value: Option<String>,
    pub(super) origin: OverrideOrigin,
}

/// Detect the scripting language of a non-shell script from its path extension
/// and optional `#!` shebang line.
pub(super) fn detect_non_shell_lang(path: &Path, body: &str) -> NonShellLang {
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        match ext.to_ascii_lowercase().as_str() {
            "py" | "pyw" => return NonShellLang::Python,
            "pl" | "pm" | "t" => return NonShellLang::Perl,
            "rb" => return NonShellLang::Ruby,
            "js" | "mjs" | "cjs" | "ts" | "mts" | "cts" => return NonShellLang::JavaScript,
            _ => {}
        }
    }
    if let Some(first) = body
        .split('\n')
        .next()
        .and_then(|l| l.trim_end_matches('\r').strip_prefix("#!"))
    {
        let lower = first.to_ascii_lowercase();
        if lower.contains("python") {
            return NonShellLang::Python;
        }
        if lower.contains("perl") {
            return NonShellLang::Perl;
        }
        if lower.contains("ruby") {
            return NonShellLang::Ruby;
        }
        if lower.contains("node") || lower.contains("deno") || lower.contains("bun") {
            return NonShellLang::JavaScript;
        }
    }
    NonShellLang::Other
}

/// Tokenize a non-shell script, skipping comments and preserving string
/// literals, identifiers, and operators.
#[allow(clippy::too_many_lines)]
pub(super) fn tokenize_non_shell(body: &str, lang: NonShellLang) -> Vec<NsToken> {
    let body = body.strip_prefix('\u{feff}').unwrap_or(body);
    let bytes = body.as_bytes();
    let mut tokens = Vec::new();
    let mut at = 0;

    // Skip shebang line if present.
    if bytes.starts_with(b"#!") {
        while at < bytes.len() && bytes[at] != b'\n' {
            at += 1;
        }
    }

    while at < bytes.len() {
        let b = bytes[at];
        match b {
            b'\n' => {
                tokens.push(NsToken::Newline);
                at += 1;
            }
            b' ' | b'\t' | b'\r' => {
                at += 1;
            }
            // Comments.
            b'#' if lang != NonShellLang::JavaScript => {
                while at < bytes.len() && bytes[at] != b'\n' {
                    at += 1;
                }
            }
            b'/' if lang == NonShellLang::JavaScript && bytes.get(at + 1) == Some(&b'/') => {
                at += 2;
                while at < bytes.len() && bytes[at] != b'\n' {
                    at += 1;
                }
            }
            b'/' if lang == NonShellLang::JavaScript && bytes.get(at + 1) == Some(&b'*') => {
                at += 2;
                while at + 1 < bytes.len() && !(bytes[at] == b'*' && bytes[at + 1] == b'/') {
                    if bytes[at] == b'\n' {
                        tokens.push(NsToken::Newline);
                    }
                    at += 1;
                }
                at = (at + 2).min(bytes.len());
            }
            // String literals.
            b'\'' | b'"' | b'`' => {
                let (tok, next) = lex_string(body, at, false, false, lang);
                tokens.push(tok);
                at = next;
            }
            // Identifiers (and Python string prefixes like r"...", f"...", rf"...").
            _ if b.is_ascii_alphabetic() || b == b'_' => {
                let start = at;
                while at < bytes.len() && (bytes[at].is_ascii_alphanumeric() || bytes[at] == b'_') {
                    at += 1;
                }
                let word = &body[start..at];
                if lang == NonShellLang::Python
                    && matches!(bytes.get(at), Some(b'\'' | b'"'))
                    && is_python_str_prefix(word)
                {
                    let is_raw = word.bytes().any(|c| matches!(c, b'r' | b'R'));
                    let is_fstring = word.bytes().any(|c| matches!(c, b'f' | b'F'));
                    let (tok, next) = lex_string(body, at, is_raw, is_fstring, lang);
                    tokens.push(tok);
                    at = next;
                } else {
                    tokens.push(NsToken::Ident(word.to_string()));
                }
            }
            // Numbers: consume digits so punctuation scanning stays aligned.
            _ if b.is_ascii_digit() => {
                while at < bytes.len() && (bytes[at].is_ascii_alphanumeric() || bytes[at] == b'_') {
                    at += 1;
                }
            }
            // Multi-character operators.
            b'=' if bytes.get(at + 1) == Some(&b'=') => {
                tokens.push(NsToken::DoubleEq);
                at += if bytes.get(at + 2) == Some(&b'=') {
                    3
                } else {
                    2
                };
            }
            b'=' if bytes.get(at + 1) == Some(&b'>') => {
                tokens.push(NsToken::FatArrow);
                at += 2;
            }
            b'!' if bytes.get(at + 1) == Some(&b'=') => {
                tokens.push(NsToken::NotEq);
                at += if bytes.get(at + 2) == Some(&b'=') {
                    3
                } else {
                    2
                };
            }
            b'<' | b'>' if bytes.get(at + 1) == Some(&b'=') => {
                tokens.push(NsToken::Cmp);
                at += 2;
            }
            b'<' if bytes.get(at + 1) == Some(&b'<') => {
                tokens.push(NsToken::Append);
                at += 2;
            }
            b'|' if bytes.get(at + 1) == Some(&b'=') => {
                tokens.push(NsToken::PipeEq);
                at += 2;
            }
            b':' if bytes.get(at + 1) == Some(&b'=') => {
                tokens.push(NsToken::ColonEq);
                at += 2;
            }
            // Relevant single-character punctuation.
            b'=' | b':' | b'[' | b']' | b'{' | b'}' | b'(' | b')' | b',' | b'.' | b';' | b'$'
            | b'@' | b'/' | b'+' | b'-' | b'*' => {
                tokens.push(NsToken::Punct(char::from(b)));
                at += 1;
            }
            _ => {
                at += 1;
            }
        }
    }

    fold_string_concat(&tokens, lang)
}

fn is_python_str_prefix(word: &str) -> bool {
    matches!(
        word.to_ascii_lowercase().as_str(),
        "r" | "u" | "f" | "b" | "fr" | "rf" | "br" | "rb"
    )
}

fn lex_string(
    body: &str,
    start: usize,
    is_raw: bool,
    is_fstring: bool,
    lang: NonShellLang,
) -> (NsToken, usize) {
    let bytes = body.as_bytes();
    let quote = bytes[start];
    let is_backtick = quote == b'`';
    let triple = !is_backtick
        && matches!(lang, NonShellLang::Python | NonShellLang::Other)
        && bytes.get(start + 1) == Some(&quote)
        && bytes.get(start + 2) == Some(&quote);

    let mut at = start + if triple { 3 } else { 1 };
    let mut out = String::new();
    while at < bytes.len() {
        if triple {
            if bytes[at] == quote
                && bytes.get(at + 1) == Some(&quote)
                && bytes.get(at + 2) == Some(&quote)
            {
                return (
                    NsToken::Str {
                        value: out,
                        is_fstring,
                        is_backtick,
                    },
                    at + 3,
                );
            }
        } else if bytes[at] == quote {
            return (
                NsToken::Str {
                    value: out,
                    is_fstring,
                    is_backtick,
                },
                at + 1,
            );
        }

        if bytes[at] == b'\\' && at + 1 < bytes.len() {
            let next = bytes[at + 1];
            if is_raw {
                out.push('\\');
                out.push(char::from(next));
            } else {
                match next {
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'\\' => out.push('\\'),
                    b'\'' => out.push('\''),
                    b'"' => out.push('"'),
                    b'`' => out.push('`'),
                    other => {
                        out.push('\\');
                        out.push(char::from(other));
                    }
                }
            }
            at += 2;
            continue;
        }

        let ch = body[at..].chars().next().unwrap_or('\0');
        out.push(ch);
        at += ch.len_utf8();
    }

    (
        NsToken::Str {
            value: out,
            is_fstring,
            is_backtick,
        },
        at,
    )
}

/// Fold explicit `Str + Str` and Python adjacent string literals
/// (`"GIT_CONFIG_" "GLOBAL"`) into a single plain string token so split-key
/// obfuscation cannot evade detection.
fn fold_string_concat(tokens: &[NsToken], lang: NonShellLang) -> Vec<NsToken> {
    let mut out: Vec<NsToken> = Vec::with_capacity(tokens.len());
    let mut depth: usize = 0;
    let mut idx = 0;
    while idx < tokens.len() {
        match &tokens[idx] {
            NsToken::Punct('(' | '[' | '{') => {
                depth += 1;
                out.push(tokens[idx].clone());
                idx += 1;
            }
            NsToken::Punct(')' | ']' | '}') => {
                depth = depth.saturating_sub(1);
                out.push(tokens[idx].clone());
                idx += 1;
            }
            NsToken::Str {
                value,
                is_fstring: false,
                is_backtick: false,
            } => {
                let mut combined = value.clone();
                idx += 1;
                loop {
                    let mut look = idx;
                    while depth > 0 && matches!(tokens.get(look), Some(NsToken::Newline)) {
                        look += 1;
                    }
                    if tokens.get(look) == Some(&NsToken::Punct('+')) {
                        let mut after_plus = look + 1;
                        while depth > 0 && matches!(tokens.get(after_plus), Some(NsToken::Newline))
                        {
                            after_plus += 1;
                        }
                        if let Some(NsToken::Str {
                            value: next_val,
                            is_fstring: false,
                            is_backtick: false,
                        }) = tokens.get(after_plus)
                        {
                            combined.push_str(next_val);
                            idx = after_plus + 1;
                            continue;
                        }
                    }
                    if lang == NonShellLang::Python {
                        if let Some(NsToken::Str {
                            value: next_val,
                            is_fstring: false,
                            is_backtick: false,
                        }) = tokens.get(look)
                        {
                            combined.push_str(next_val);
                            idx = look + 1;
                            continue;
                        }
                    }
                    break;
                }
                out.push(NsToken::Str {
                    value: combined,
                    is_fstring: false,
                    is_backtick: false,
                });
            }
            _ => {
                out.push(tokens[idx].clone());
                idx += 1;
            }
        }
    }
    out
}

fn next_non_nl(tokens: &[NsToken], mut idx: usize) -> Option<usize> {
    while idx < tokens.len() {
        if tokens[idx] != NsToken::Newline {
            return Some(idx);
        }
        idx += 1;
    }
    None
}

fn prev_non_nl(tokens: &[NsToken], idx: usize) -> Option<usize> {
    let mut cur = idx;
    while cur > 0 {
        cur -= 1;
        if tokens[cur] != NsToken::Newline {
            return Some(cur);
        }
    }
    None
}

/// Collect a value expression starting at `start` up to the next top-level
/// delimiter (`,`, `;`, `Newline`, `)`, `]`, `}`).
fn collect_expr_tokens(tokens: &[NsToken], start: usize) -> Vec<NsToken> {
    let Some(mut at) = next_non_nl(tokens, start) else {
        return Vec::new();
    };
    let mut expr = Vec::new();
    let mut depth: usize = 0;
    while at < tokens.len() {
        match &tokens[at] {
            NsToken::Punct('(' | '[' | '{') => {
                depth += 1;
                expr.push(tokens[at].clone());
            }
            NsToken::Punct(')' | ']' | '}') => {
                if depth == 0 {
                    break;
                }
                depth -= 1;
                expr.push(tokens[at].clone());
            }
            NsToken::Punct(',' | ';') | NsToken::Newline if depth == 0 => break,
            NsToken::Newline => {}
            other => expr.push(other.clone()),
        }
        at += 1;
    }
    expr
}

/// Find the index of the closing delimiter matching `tokens[open]`.
fn matching_close(tokens: &[NsToken], open: usize) -> Option<usize> {
    let (open_ch, close_ch) = match tokens.get(open) {
        Some(NsToken::Punct('(')) => ('(', ')'),
        Some(NsToken::Punct('[')) => ('[', ']'),
        Some(NsToken::Punct('{')) => ('{', '}'),
        _ => return None,
    };
    let mut depth = 0usize;
    for (idx, tok) in tokens.iter().enumerate().skip(open) {
        if tok == &NsToken::Punct(open_ch) {
            depth += 1;
        } else if tok == &NsToken::Punct(close_ch) {
            depth -= 1;
            if depth == 0 {
                return Some(idx);
            }
        }
    }
    None
}

fn resolve_git_config_key(
    tok: &NsToken,
    key_aliases: &HashMap<String, String>,
    allow_bare_ident: bool,
) -> Option<String> {
    match tok {
        NsToken::Str {
            value,
            is_fstring: false,
            is_backtick: false,
        } if is_git_config_var(value) => Some(value.clone()),
        NsToken::Ident(name) => {
            if allow_bare_ident && is_git_config_var(name) {
                Some(name.clone())
            } else {
                key_aliases.get(name).cloned()
            }
        }
        _ => None,
    }
}

/// Extract any `GIT_CONFIG*` assignments inside a shell command string.
fn shell_text_git_config_overrides(shell_text: &str) -> Vec<(String, String)> {
    let expanded = expand_shell_commands(shell_text);
    let mut found = Vec::new();
    for segment in &expanded.segments {
        let mut tokens = shell_tokens(segment);
        strip_reserved_words(&mut tokens);
        if tokens.is_empty() {
            continue;
        }
        found.extend(git_config_envs_in_segment(segment, &tokens));
    }
    found
}

#[derive(Debug, Clone)]
enum ArgvElem {
    Lit(String),
    Ident(String),
    SysExecutable,
    Other,
}

#[derive(Default)]
struct ScriptAliases {
    keys: HashMap<String, String>,
    shell_cmds: HashMap<String, Vec<(String, String)>>,
    strings: HashMap<String, String>,
    argvs: HashMap<String, Vec<ArgvElem>>,
}

/// Extract all `GIT_CONFIG*` environment variable writes/exports performed by
/// a non-shell script. Mere mentions inside comments, docstrings, assertions,
/// denylists, reads, deletes, or direct argument vectors with shell disabled
/// are ignored.
pub(super) fn extract_non_shell_overrides(
    tokens: &[NsToken],
    lang: NonShellLang,
) -> Vec<EnvOverride> {
    extract_non_shell_overrides_inner(tokens, lang, 0)
}

fn extract_non_shell_overrides_inner(
    tokens: &[NsToken],
    lang: NonShellLang,
    inline_depth: usize,
) -> Vec<EnvOverride> {
    let aliases = collect_script_aliases(tokens);
    let mut overrides = Vec::new();
    let mut stack: Vec<(char, usize)> = Vec::new();

    for idx in 0..tokens.len() {
        match &tokens[idx] {
            NsToken::Punct('(') => {
                collect_call_overrides(tokens, idx, lang, &aliases, &mut overrides, inline_depth);
                stack.push(('(', idx));
            }
            NsToken::Punct('[') => {
                collect_subscript_override(tokens, idx, &aliases.keys, &mut overrides);
                stack.push(('[', idx));
            }
            NsToken::Punct('{') => {
                collect_perl_env_brace_override(tokens, idx, &aliases.keys, &mut overrides);
                stack.push(('{', idx));
            }
            NsToken::Punct(')' | ']' | '}') => {
                stack.pop();
            }
            NsToken::Punct('.') => {
                collect_attr_override(tokens, idx, &mut overrides);
            }
            NsToken::Str {
                value,
                is_backtick: true,
                ..
            } if matches!(lang, NonShellLang::Perl | NonShellLang::Ruby) => {
                for (var, raw_val) in shell_text_git_config_overrides(value) {
                    overrides.push(EnvOverride {
                        var,
                        value_tokens: Vec::new(),
                        raw_shell_value: Some(raw_val),
                        origin: OverrideOrigin::Unbound,
                    });
                }
            }
            _ => {
                collect_kv_or_kwarg_override(tokens, idx, &stack, &aliases.keys, &mut overrides);
            }
        }
    }

    overrides
}

fn collect_script_aliases(tokens: &[NsToken]) -> ScriptAliases {
    let mut aliases = ScriptAliases::default();
    for idx in 0..tokens.len() {
        let NsToken::Ident(name) = &tokens[idx] else {
            continue;
        };
        if prev_non_nl(tokens, idx).is_some_and(|p| tokens[p] == NsToken::Punct('.')) {
            continue;
        }
        let Some(eq) = next_non_nl(tokens, idx + 1) else {
            continue;
        };
        if tokens[eq] != NsToken::Punct('=') {
            continue;
        }
        let Some(rhs) = next_non_nl(tokens, eq + 1) else {
            continue;
        };
        match &tokens[rhs] {
            NsToken::Str {
                value,
                is_fstring: false,
                is_backtick: false,
            } => {
                let standalone = tokens.get(rhs + 1).is_none_or(|t| {
                    matches!(
                        t,
                        NsToken::Newline | NsToken::Punct(';' | ',' | ')' | ']' | '}')
                    )
                });
                if standalone {
                    aliases.strings.insert(name.clone(), value.clone());
                    if is_git_config_var(value) {
                        aliases.keys.insert(name.clone(), value.clone());
                    } else {
                        let shell_ovs = shell_text_git_config_overrides(value);
                        if !shell_ovs.is_empty() {
                            aliases.shell_cmds.insert(name.clone(), shell_ovs);
                        }
                    }
                }
            }
            NsToken::Punct('[' | '(') => {
                if let Some(close) = matching_close(tokens, rhs) {
                    let elems = extract_argv_list(&tokens[rhs + 1..close]);
                    if !elems.is_empty() {
                        aliases.argvs.insert(name.clone(), elems);
                    }
                }
            }
            _ => {}
        }
    }
    aliases
}

fn is_process_env_receiver(tokens: &[NsToken], end_excl: usize) -> bool {
    let Some(last) = prev_non_nl(tokens, end_excl) else {
        return false;
    };
    match &tokens[last] {
        NsToken::Ident(n) if n == "ENV" => true,
        NsToken::Ident(n) if matches!(n.as_str(), "environ" | "env") => {
            let Some(dot) = prev_non_nl(tokens, last) else {
                return false;
            };
            if tokens[dot] != NsToken::Punct('.') {
                return false;
            }
            prev_non_nl(tokens, dot).is_some_and(|p| {
                matches!(&tokens[p], NsToken::Ident(m) if matches!(m.as_str(), "os" | "process"))
            })
        }
        _ => false,
    }
}

fn local_ident_receiver(tokens: &[NsToken], end_excl: usize) -> Option<String> {
    if is_process_env_receiver(tokens, end_excl) {
        return None;
    }
    let last = prev_non_nl(tokens, end_excl)?;
    let NsToken::Ident(name) = &tokens[last] else {
        return None;
    };
    if prev_non_nl(tokens, last).is_some_and(|p| tokens[p] == NsToken::Punct('.')) {
        return None;
    }
    Some(name.clone())
}

/// Find the name of the `def <fn_name>(...)` enclosing `pos`, if any.
fn enclosing_def_name(tokens: &[NsToken], pos: usize) -> Option<String> {
    let mut cur = pos;
    while cur > 0 {
        cur -= 1;
        if tokens[cur] == NsToken::Ident("def".to_string()) {
            if let Some(name_idx) = next_non_nl(tokens, cur + 1) {
                if let NsToken::Ident(fn_name) = &tokens[name_idx] {
                    return Some(fn_name.clone());
                }
            }
        }
    }
    None
}

/// Determine the origin of a mapping literal (`{ ... }` or `dict(...)`)
/// opened at `open_idx`.
fn mapping_origin(tokens: &[NsToken], open_idx: usize, stack: &[(char, usize)]) -> OverrideOrigin {
    let Some(prev) = prev_non_nl(tokens, open_idx) else {
        return OverrideOrigin::Unbound;
    };
    // `env = { ... }` or `env = dict(...)` or keyword arg `env={ ... }`
    if tokens[prev] == NsToken::Punct('=') {
        if let Some(lhs) = prev_non_nl(tokens, prev) {
            if let NsToken::Ident(lhs_name) = &tokens[lhs] {
                if lhs_name == "env" {
                    if let Some(&('(', call_open)) = stack.iter().rev().find(|(ch, _)| *ch == '(') {
                        if prev_non_nl(tokens, call_open).is_some_and(
                            |p| matches!(&tokens[p], NsToken::Ident(c) if is_exec_sink_callee(c)),
                        ) {
                            return OverrideOrigin::ExecCall(call_open);
                        }
                    }
                }
                if !prev_non_nl(tokens, lhs).is_some_and(|p| tokens[p] == NsToken::Punct('.')) {
                    return OverrideOrigin::LocalBinding(lhs_name.clone());
                }
            }
        }
        return OverrideOrigin::Unbound;
    }
    // `os.environ |= { ... }` or `env |= { ... }`
    if tokens[prev] == NsToken::PipeEq {
        if is_process_env_receiver(tokens, prev) {
            return OverrideOrigin::ProcessWide;
        }
        if let Some(name) = local_ident_receiver(tokens, prev) {
            return OverrideOrigin::LocalBinding(name);
        }
        return OverrideOrigin::Unbound;
    }
    // `return { ... }` inside `def _git_env(...)`
    if tokens[prev] == NsToken::Ident("return".to_string()) {
        if let Some(fn_name) = enclosing_def_name(tokens, prev) {
            return OverrideOrigin::HelperReturn(fn_name);
        }
        return OverrideOrigin::Unbound;
    }
    // `{ ... }` passed as an argument to `update(...)`, `Object.assign(process.env, ...)`,
    // or a Ruby/JS exec call `system({ ... }, ...)` / `spawnSync(..., { env: { ... } })`.
    if let Some(&('(', call_open)) = stack.iter().rev().find(|(ch, _)| *ch == '(') {
        if let Some(callee_idx) = prev_non_nl(tokens, call_open) {
            if let NsToken::Ident(callee) = &tokens[callee_idx] {
                if callee == "update" {
                    if let Some(dot) = prev_non_nl(tokens, callee_idx) {
                        if tokens[dot] == NsToken::Punct('.') {
                            if is_process_env_receiver(tokens, dot) {
                                return OverrideOrigin::ProcessWide;
                            }
                            if let Some(name) = local_ident_receiver(tokens, dot) {
                                return OverrideOrigin::LocalBinding(name);
                            }
                        }
                    }
                }
                if callee == "assign" {
                    if let Some(first) = next_non_nl(tokens, call_open + 1) {
                        if tokens.get(first..first + 3).is_some_and(|s| {
                            s == [
                                NsToken::Ident("process".to_string()),
                                NsToken::Punct('.'),
                                NsToken::Ident("env".to_string()),
                            ]
                        }) {
                            return OverrideOrigin::ProcessWide;
                        }
                    }
                }
                if is_exec_sink_callee(callee) {
                    return OverrideOrigin::ExecCall(call_open);
                }
            }
        }
    }
    OverrideOrigin::Unbound
}

fn call_receiver_origin(tokens: &[NsToken], callee_idx: usize, callee: &str) -> OverrideOrigin {
    if matches!(callee, "putenv" | "setenv") {
        return OverrideOrigin::ProcessWide;
    }
    let Some(dot) = prev_non_nl(tokens, callee_idx) else {
        return OverrideOrigin::Unbound;
    };
    if tokens[dot] != NsToken::Punct('.') {
        return OverrideOrigin::Unbound;
    }
    if is_process_env_receiver(tokens, dot) {
        return OverrideOrigin::ProcessWide;
    }
    if let Some(name) = local_ident_receiver(tokens, dot) {
        return OverrideOrigin::LocalBinding(name);
    }
    OverrideOrigin::Unbound
}

fn collect_call_overrides(
    tokens: &[NsToken],
    open: usize,
    lang: NonShellLang,
    aliases: &ScriptAliases,
    overrides: &mut Vec<EnvOverride>,
    inline_depth: usize,
) {
    let Some(prev) = prev_non_nl(tokens, open) else {
        return;
    };
    let NsToken::Ident(callee) = &tokens[prev] else {
        return;
    };
    let Some(close) = matching_close(tokens, open) else {
        return;
    };
    let inner = &tokens[open + 1..close];
    if matches!(
        callee.as_str(),
        "putenv" | "setenv" | "setdefault" | "store" | "set"
    ) {
        let origin = call_receiver_origin(tokens, prev, callee);
        collect_setter_call_override(inner, &aliases.keys, origin, overrides);
    } else if matches!(callee.as_str(), "update" | "dict") {
        let origin = if callee == "update" {
            call_receiver_origin(tokens, prev, callee)
        } else {
            mapping_origin(tokens, prev, &[])
        };
        collect_pair_sequence_overrides(inner, &aliases.keys, &origin, overrides);
    }
    if is_exec_sink_callee(callee) {
        collect_exec_sink_overrides(callee, open, inner, lang, aliases, overrides, inline_depth);
    }
}

fn collect_subscript_override(
    tokens: &[NsToken],
    open: usize,
    key_aliases: &HashMap<String, String>,
    overrides: &mut Vec<EnvOverride>,
) {
    let Some(close) = matching_close(tokens, open) else {
        return;
    };
    let Some(eq) = next_non_nl(tokens, close + 1) else {
        return;
    };
    if tokens[eq] != NsToken::Punct('=') {
        return;
    }
    if let Some(key_idx) = next_non_nl(tokens, open + 1) {
        if next_non_nl(tokens, key_idx + 1) == Some(close) {
            if let Some(var) = resolve_git_config_key(&tokens[key_idx], key_aliases, false) {
                let origin = if is_process_env_receiver(tokens, open) {
                    OverrideOrigin::ProcessWide
                } else if let Some(name) = local_ident_receiver(tokens, open) {
                    OverrideOrigin::LocalBinding(name)
                } else {
                    OverrideOrigin::Unbound
                };
                overrides.push(EnvOverride {
                    var,
                    value_tokens: collect_expr_tokens(tokens, eq + 1),
                    raw_shell_value: None,
                    origin,
                });
            }
        }
    }
}

fn collect_perl_env_brace_override(
    tokens: &[NsToken],
    open: usize,
    key_aliases: &HashMap<String, String>,
    overrides: &mut Vec<EnvOverride>,
) {
    if !prev_non_nl(tokens, open)
        .is_some_and(|p| matches!(&tokens[p], NsToken::Ident(n) if n == "ENV"))
    {
        return;
    }
    let Some(close) = matching_close(tokens, open) else {
        return;
    };
    let Some(eq) = next_non_nl(tokens, close + 1) else {
        return;
    };
    if tokens[eq] != NsToken::Punct('=') {
        return;
    }
    let val = collect_expr_tokens(tokens, eq + 1);
    for tok in &tokens[open + 1..close] {
        if let Some(var) = resolve_git_config_key(tok, key_aliases, true) {
            overrides.push(EnvOverride {
                var,
                value_tokens: val.clone(),
                raw_shell_value: None,
                origin: OverrideOrigin::ProcessWide,
            });
        }
    }
}

fn collect_attr_override(tokens: &[NsToken], dot: usize, overrides: &mut Vec<EnvOverride>) {
    let Some(prop) = next_non_nl(tokens, dot + 1) else {
        return;
    };
    let NsToken::Ident(name) = &tokens[prop] else {
        return;
    };
    if !is_git_config_var(name) {
        return;
    }
    if let Some(eq) = next_non_nl(tokens, prop + 1) {
        if tokens[eq] == NsToken::Punct('=') {
            let origin = if is_process_env_receiver(tokens, dot) {
                OverrideOrigin::ProcessWide
            } else {
                OverrideOrigin::Unbound
            };
            overrides.push(EnvOverride {
                var: name.clone(),
                value_tokens: collect_expr_tokens(tokens, eq + 1),
                raw_shell_value: None,
                origin,
            });
        }
    }
}

fn collect_kv_or_kwarg_override(
    tokens: &[NsToken],
    idx: usize,
    stack: &[(char, usize)],
    key_aliases: &HashMap<String, String>,
    overrides: &mut Vec<EnvOverride>,
) {
    // Dict / object literal entry inside `{ ... }`: `<key> : <val>`
    if let Some(&('{', brace_open)) = stack.last() {
        let prev_is_entry_start = prev_non_nl(tokens, idx)
            .is_some_and(|p| matches!(tokens[p], NsToken::Punct('{' | ',' | ';')));
        if prev_is_entry_start {
            if let Some(colon) = next_non_nl(tokens, idx + 1) {
                if tokens[colon] == NsToken::Punct(':') {
                    if let Some(var) = resolve_git_config_key(&tokens[idx], key_aliases, true) {
                        let origin = mapping_origin(tokens, brace_open, &stack[..stack.len() - 1]);
                        overrides.push(EnvOverride {
                            var,
                            value_tokens: collect_expr_tokens(tokens, colon + 1),
                            raw_shell_value: None,
                            origin,
                        });
                    }
                }
            }
        }
    }

    // Perl / Ruby fat-arrow entry `<key> => <val>`
    let prev_is_pair_start = prev_non_nl(tokens, idx)
        .is_some_and(|p| matches!(tokens[p], NsToken::Punct('{' | '(' | ',' | ';')));
    if prev_is_pair_start {
        if let Some(arrow) = next_non_nl(tokens, idx + 1) {
            if tokens[arrow] == NsToken::FatArrow {
                if let Some(var) = resolve_git_config_key(&tokens[idx], key_aliases, true) {
                    let origin = if let Some(&('{', brace_open)) = stack.last() {
                        mapping_origin(tokens, brace_open, &stack[..stack.len() - 1])
                    } else {
                        OverrideOrigin::Unbound
                    };
                    overrides.push(EnvOverride {
                        var,
                        value_tokens: collect_expr_tokens(tokens, arrow + 1),
                        raw_shell_value: None,
                        origin,
                    });
                }
            }
        }
    }

    // Keyword argument inside `(...)`: `GIT_CONFIG_* = <val>`
    if let Some(&('(', paren_open)) = stack.last() {
        let prev_is_arg_start = prev_non_nl(tokens, idx)
            .is_some_and(|p| matches!(tokens[p], NsToken::Punct('(' | ',')));
        if prev_is_arg_start {
            if let NsToken::Ident(name) = &tokens[idx] {
                if is_git_config_var(name) {
                    if let Some(eq) = next_non_nl(tokens, idx + 1) {
                        if tokens[eq] == NsToken::Punct('=') {
                            let origin = prev_non_nl(tokens, paren_open).map_or(
                                OverrideOrigin::Unbound,
                                |callee_idx| match &tokens[callee_idx] {
                                    NsToken::Ident(c) if c == "update" => {
                                        call_receiver_origin(tokens, callee_idx, c)
                                    }
                                    NsToken::Ident(c) if c == "dict" => mapping_origin(
                                        tokens,
                                        callee_idx,
                                        &stack[..stack.len() - 1],
                                    ),
                                    _ => OverrideOrigin::Unbound,
                                },
                            );
                            overrides.push(EnvOverride {
                                var: name.clone(),
                                value_tokens: collect_expr_tokens(tokens, eq + 1),
                                raw_shell_value: None,
                                origin,
                            });
                        }
                    }
                }
            }
        }
    }
}

fn collect_setter_call_override(
    inner: &[NsToken],
    key_aliases: &HashMap<String, String>,
    origin: OverrideOrigin,
    overrides: &mut Vec<EnvOverride>,
) {
    let Some(first) = next_non_nl(inner, 0) else {
        return;
    };
    let Some(comma) = next_non_nl(inner, first + 1) else {
        return;
    };
    if inner[comma] != NsToken::Punct(',') {
        return;
    }
    if let Some(var) = resolve_git_config_key(&inner[first], key_aliases, false) {
        overrides.push(EnvOverride {
            var,
            value_tokens: collect_expr_tokens(inner, comma + 1),
            raw_shell_value: None,
            origin,
        });
    }
}

fn collect_pair_sequence_overrides(
    inner: &[NsToken],
    key_aliases: &HashMap<String, String>,
    origin: &OverrideOrigin,
    overrides: &mut Vec<EnvOverride>,
) {
    for idx in 0..inner.len() {
        if !matches!(inner[idx], NsToken::Punct('(' | '[')) {
            continue;
        }
        let Some(close) = matching_close(inner, idx) else {
            continue;
        };
        let pair = &inner[idx + 1..close];
        collect_setter_call_override(pair, key_aliases, origin.clone(), overrides);
    }
}

fn is_exec_sink_callee(name: &str) -> bool {
    matches!(
        name,
        "system"
            | "popen"
            | "run"
            | "Popen"
            | "call"
            | "check_call"
            | "check_output"
            | "exec"
            | "execSync"
            | "execFile"
            | "execFileSync"
            | "spawn"
            | "spawnSync"
            | "open3"
            | "capture3"
            | "capture2"
            | "capture2e"
            | "popen3"
            | "popen2"
            | "qx"
    )
}

fn trim_newlines(slice: &[NsToken]) -> &[NsToken] {
    let mut start = 0;
    let mut end = slice.len();
    while start < end && slice[start] == NsToken::Newline {
        start += 1;
    }
    while end > start && slice[end - 1] == NsToken::Newline {
        end -= 1;
    }
    &slice[start..end]
}

fn is_python_none_expr(expr: &[NsToken]) -> bool {
    matches!(trim_newlines(expr), [NsToken::Ident(n)] if n == "None")
}

fn extract_executable_elem(expr: &[NsToken]) -> ArgvElem {
    let expr = unwrap_value_wrappers(expr);
    match expr {
        [NsToken::Str {
            value,
            is_fstring: false,
            is_backtick: false,
        }] => ArgvElem::Lit(value.clone()),
        [NsToken::Ident(name)] => ArgvElem::Ident(name.clone()),
        [NsToken::Ident(m), NsToken::Punct('.'), NsToken::Ident(attr)]
            if m == "sys" && attr == "executable" =>
        {
            ArgvElem::SysExecutable
        }
        _ => ArgvElem::Other,
    }
}

fn extract_argv_elem(expr: &[NsToken]) -> ArgvElem {
    let expr = trim_newlines(expr);
    match expr {
        [NsToken::Str { value, .. }] => ArgvElem::Lit(value.clone()),
        [NsToken::Ident(name)] => ArgvElem::Ident(name.clone()),
        [NsToken::Ident(m), NsToken::Punct('.'), NsToken::Ident(attr)]
            if m == "sys" && attr == "executable" =>
        {
            ArgvElem::SysExecutable
        }
        _ => ArgvElem::Other,
    }
}

fn extract_argv_list(inner: &[NsToken]) -> Vec<ArgvElem> {
    split_top_level(inner, &NsToken::Punct(','))
        .into_iter()
        .map(trim_newlines)
        .filter(|part| !part.is_empty())
        .map(extract_argv_elem)
        .collect()
}

fn push_shell_overrides(shell_text: &str, call_open: usize, overrides: &mut Vec<EnvOverride>) {
    for (var, raw_val) in shell_text_git_config_overrides(shell_text) {
        overrides.push(EnvOverride {
            var,
            value_tokens: Vec::new(),
            raw_shell_value: Some(raw_val),
            origin: OverrideOrigin::ExecCall(call_open),
        });
    }
}

fn inspect_shell_arg_expr(
    arg: &[NsToken],
    call_open: usize,
    aliases: &ScriptAliases,
    overrides: &mut Vec<EnvOverride>,
) {
    let arg = trim_newlines(arg);
    match arg {
        [NsToken::Str { value, .. }] => {
            push_shell_overrides(value, call_open, overrides);
        }
        [NsToken::Ident(name)] => {
            if let Some(found) = aliases.shell_cmds.get(name) {
                for (var, raw_val) in found {
                    overrides.push(EnvOverride {
                        var: var.clone(),
                        value_tokens: Vec::new(),
                        raw_shell_value: Some(raw_val.clone()),
                        origin: OverrideOrigin::ExecCall(call_open),
                    });
                }
            }
        }
        _ if arg.len() >= 2
            && matches!(arg[0], NsToken::Punct('[' | '('))
            && matching_close(arg, 0) == Some(arg.len() - 1) =>
        {
            // Python `subprocess.run(["cmd"], shell=True)` passes only element 0 to `/bin/sh -c`.
            let parts = split_top_level(&arg[1..arg.len() - 1], &NsToken::Punct(','));
            if let Some(first) = parts.first() {
                inspect_shell_arg_expr(first, call_open, aliases, overrides);
            }
        }
        _ => {}
    }
}

fn resolve_argv_elem_str<'a>(elem: &'a ArgvElem, aliases: &'a ScriptAliases) -> Option<&'a str> {
    match elem {
        ArgvElem::Lit(s) => Some(s.as_str()),
        ArgvElem::Ident(name) => aliases.strings.get(name).map(String::as_str),
        ArgvElem::SysExecutable => Some("python3"),
        ArgvElem::Other => None,
    }
}

fn is_shell_code_flag(flag: &str) -> bool {
    if matches!(flag, "-c" | "--command" | "/c" | "/C") {
        return true;
    }
    if let Some(short) = flag.strip_prefix('-') {
        if !short.is_empty() && !short.starts_with('-') && short.contains('c') {
            return true;
        }
    }
    false
}

/// Inspect a direct argument vector (`shell=False` / `execve` semantics).
/// Literal arguments passed to ordinary programs (e.g. `echo`, `printf`, `git`)
/// are NOT environment writes. Only explicit `env` assignments, shell `-c`
/// code operands, and inline interpreter code (`python -c`, `node -e`, etc.)
/// are inspected.
#[allow(clippy::too_many_lines)]
fn inspect_direct_argv(
    argv: &[ArgvElem],
    call_open: usize,
    aliases: &ScriptAliases,
    overrides: &mut Vec<EnvOverride>,
    inline_depth: usize,
) {
    let mut idx = 0usize;
    while idx < argv.len() {
        let Some(cmd_raw) = resolve_argv_elem_str(&argv[idx], aliases) else {
            return;
        };
        let cmd_name = basename(cmd_raw);
        if cmd_name == "env" {
            idx += 1;
            while idx < argv.len() {
                let Some(tok) = resolve_argv_elem_str(&argv[idx], aliases) else {
                    return;
                };
                if tok == "--" {
                    idx += 1;
                    break;
                }
                if matches!(
                    tok,
                    "-u" | "--unset" | "-C" | "--chdir" | "-P" | "-a" | "--argv0"
                ) {
                    idx += 2;
                    continue;
                }
                if matches!(tok, "-S" | "--split-string") {
                    if let Some(split_arg) = argv
                        .get(idx + 1)
                        .and_then(|e| resolve_argv_elem_str(e, aliases))
                    {
                        let split_words: Vec<ArgvElem> = command_argv(split_arg)
                            .into_iter()
                            .map(ArgvElem::Lit)
                            .collect();
                        let mut prefixed = Vec::with_capacity(split_words.len() + 1);
                        prefixed.push(ArgvElem::Lit("env".to_string()));
                        prefixed.extend(split_words);
                        inspect_direct_argv(&prefixed, call_open, aliases, overrides, inline_depth);
                    }
                    idx += 2;
                    continue;
                }
                if let Some(split_arg) = tok.strip_prefix("--split-string=") {
                    let split_words: Vec<ArgvElem> = command_argv(split_arg)
                        .into_iter()
                        .map(ArgvElem::Lit)
                        .collect();
                    let mut prefixed = Vec::with_capacity(split_words.len() + 1);
                    prefixed.push(ArgvElem::Lit("env".to_string()));
                    prefixed.extend(split_words);
                    inspect_direct_argv(&prefixed, call_open, aliases, overrides, inline_depth);
                    idx += 1;
                    continue;
                }
                if tok.starts_with('-') {
                    idx += 1;
                    continue;
                }
                if let Some((var, raw_val)) = git_config_var_assignment(tok) {
                    overrides.push(EnvOverride {
                        var,
                        value_tokens: Vec::new(),
                        raw_shell_value: Some(raw_val),
                        origin: OverrideOrigin::ExecCall(call_open),
                    });
                    idx += 1;
                    continue;
                }
                if assignment(tok).is_some() {
                    idx += 1;
                    continue;
                }
                break;
            }
            continue;
        }
        if is_prefix_launcher(cmd_raw) {
            let mut literal_tail = Vec::new();
            for elem in &argv[idx..] {
                if let Some(s) = resolve_argv_elem_str(elem, aliases) {
                    literal_tail.push(s.to_string());
                } else {
                    break;
                }
            }
            if let Some(rel_next) = skip_launcher_options(cmd_raw, &literal_tail, 1) {
                idx += rel_next;
                continue;
            }
            return;
        }
        break;
    }

    let Some(cmd_raw) = argv
        .get(idx)
        .and_then(|e| resolve_argv_elem_str(e, aliases))
    else {
        return;
    };
    let cmd_base = basename(cmd_raw)
        .strip_suffix(".exe")
        .unwrap_or_else(|| basename(cmd_raw));

    // Shell with `-c` / `--command` / `/c`: inspect only the code operand.
    if is_shell(cmd_base) || cmd_base.eq_ignore_ascii_case("cmd") {
        let mut at = idx + 1;
        while at < argv.len() {
            let Some(tok) = resolve_argv_elem_str(&argv[at], aliases) else {
                break;
            };
            if tok == "--" {
                break;
            }
            if is_shell_code_flag(tok) {
                if let Some(code_elem) = argv.get(at + 1) {
                    match code_elem {
                        ArgvElem::Lit(code) => push_shell_overrides(code, call_open, overrides),
                        ArgvElem::Ident(name) => {
                            if let Some(found) = aliases.shell_cmds.get(name) {
                                for (var, raw_val) in found {
                                    overrides.push(EnvOverride {
                                        var: var.clone(),
                                        value_tokens: Vec::new(),
                                        raw_shell_value: Some(raw_val.clone()),
                                        origin: OverrideOrigin::ExecCall(call_open),
                                    });
                                }
                            } else if let Some(s) = aliases.strings.get(name) {
                                push_shell_overrides(s, call_open, overrides);
                            }
                        }
                        _ => {}
                    }
                }
                return;
            }
            if matches!(tok, "-o" | "+o") {
                at += 2;
                continue;
            }
            if tok.starts_with('-') || tok.starts_with('+') {
                at += 1;
                continue;
            }
            break;
        }
        return;
    }

    // Inline code in a non-shell interpreter (`python3 -c`, `node -e`, `ruby -e`, `perl -e`).
    if inline_depth == 0 {
        let target_lang = if cmd_base.starts_with("python") {
            Some((NonShellLang::Python, &["-c"][..]))
        } else if matches!(cmd_base, "node" | "nodejs" | "deno" | "bun") {
            Some((
                NonShellLang::JavaScript,
                &["-e", "--eval", "-p", "--print"][..],
            ))
        } else if cmd_base.starts_with("ruby") {
            Some((NonShellLang::Ruby, &["-e"][..]))
        } else if cmd_base.starts_with("perl") {
            Some((NonShellLang::Perl, &["-e", "-E"][..]))
        } else {
            None
        };
        if let Some((interp_lang, code_flags)) = target_lang {
            let mut at = idx + 1;
            while at < argv.len() {
                let Some(tok) = resolve_argv_elem_str(&argv[at], aliases) else {
                    break;
                };
                if tok == "--" {
                    break;
                }
                if code_flags.contains(&tok) {
                    if let Some(code) = argv
                        .get(at + 1)
                        .and_then(|e| resolve_argv_elem_str(e, aliases))
                    {
                        let sub_tokens = tokenize_non_shell(code, interp_lang);
                        for mut sub_ov in extract_non_shell_overrides_inner(
                            &sub_tokens,
                            interp_lang,
                            inline_depth + 1,
                        ) {
                            sub_ov.origin = OverrideOrigin::ExecCall(call_open);
                            overrides.push(sub_ov);
                        }
                    }
                    return;
                }
                if !tok.starts_with('-') {
                    break;
                }
                at += 1;
            }
        }
    }
}

fn is_falsy_shell_kwarg(rhs: &[NsToken]) -> bool {
    let rhs = trim_newlines(rhs);
    rhs.len() == 1
        && matches!(
            &rhs[0],
            NsToken::Ident(n) if matches!(n.as_str(), "False" | "None" | "false" | "null" | "undefined")
        )
}

fn js_options_has_shell(opt: &[NsToken]) -> bool {
    let opt = trim_newlines(opt);
    if opt.len() < 2
        || opt[0] != NsToken::Punct('{')
        || matching_close(opt, 0) != Some(opt.len() - 1)
    {
        return false;
    }
    let body = &opt[1..opt.len() - 1];
    for entry in split_top_level(body, &NsToken::Punct(',')) {
        let entry = trim_newlines(entry);
        if entry.len() >= 3 && entry[1] == NsToken::Punct(':') {
            let is_shell_key = matches!(&entry[0], NsToken::Ident(k) if k == "shell")
                || matches!(&entry[0], NsToken::Str { value, .. } if value == "shell");
            if is_shell_key {
                return !is_falsy_shell_kwarg(&entry[2..]);
            }
        }
    }
    false
}

/// Inspect an execution sink call according to its actual call form:
/// shell-string execution, direct argument vector (`shell=False`), or mixed
/// Ruby/Perl/Node forms.
#[allow(clippy::too_many_lines)]
fn collect_exec_sink_overrides(
    callee: &str,
    call_open: usize,
    inner: &[NsToken],
    lang: NonShellLang,
    aliases: &ScriptAliases,
    overrides: &mut Vec<EnvOverride>,
    inline_depth: usize,
) {
    let raw_args = split_top_level(inner, &NsToken::Punct(','));
    let args: Vec<&[NsToken]> = raw_args
        .into_iter()
        .map(trim_newlines)
        .filter(|a| !a.is_empty())
        .collect();
    if args.is_empty() {
        return;
    }

    // 1. Always-shell sinks: `popen`, `exec`, `execSync`, `qx`, and Python `os.system`.
    if matches!(callee, "popen" | "exec" | "execSync" | "qx")
        || (callee == "system" && lang == NonShellLang::Python)
    {
        inspect_shell_arg_expr(args[0], call_open, aliases, overrides);
        if callee == "exec" && lang == NonShellLang::Python && inline_depth == 0 {
            if let [NsToken::Str { value, .. }] = args[0] {
                let sub_tokens = tokenize_non_shell(value, NonShellLang::Python);
                for mut sub_ov in
                    extract_non_shell_overrides_inner(&sub_tokens, NonShellLang::Python, 1)
                {
                    sub_ov.origin = OverrideOrigin::ExecCall(call_open);
                    overrides.push(sub_ov);
                }
            }
        }
        return;
    }

    // 2. Python `subprocess` dual-mode sinks (`run`, `Popen`, `call`, `check_call`, `check_output`).
    if matches!(
        callee,
        "run" | "Popen" | "call" | "check_call" | "check_output"
    ) {
        let mut cmd_arg: Option<&[NsToken]> = None;
        let mut executable_arg: Option<&[NsToken]> = None;
        let mut shell_enabled = false;
        let mut has_kw_splat = false;
        let mut has_pos_splat = false;
        let mut positional_idx = 0usize;

        for arg in &args {
            if arg.len() >= 2 && arg[0] == NsToken::Punct('*') && arg[1] == NsToken::Punct('*') {
                has_kw_splat = true;
                continue;
            }
            if arg.first() == Some(&NsToken::Punct('*')) {
                has_pos_splat = true;
                continue;
            }
            if arg.len() >= 3 && arg[1] == NsToken::Punct('=') {
                if let NsToken::Ident(k) = &arg[0] {
                    let rhs = trim_newlines(&arg[2..]);
                    if k == "shell" {
                        shell_enabled = !is_falsy_shell_kwarg(rhs);
                    } else if k == "args" {
                        cmd_arg = Some(rhs);
                    } else if k == "executable" {
                        executable_arg = (!is_python_none_expr(rhs)).then_some(rhs);
                    }
                    continue;
                }
            }
            if !has_pos_splat {
                if positional_idx == 0 && cmd_arg.is_none() {
                    cmd_arg = Some(arg);
                } else if positional_idx == 2
                    && executable_arg.is_none()
                    && !is_python_none_expr(arg)
                {
                    executable_arg = Some(arg);
                }
                positional_idx += 1;
            }
        }

        let Some(cmd) = cmd_arg else {
            return;
        };
        let is_list_or_tuple = cmd.len() >= 2
            && matches!(cmd[0], NsToken::Punct('[' | '('))
            && matching_close(cmd, 0) == Some(cmd.len() - 1);

        if shell_enabled || (has_kw_splat && !is_list_or_tuple) {
            inspect_shell_arg_expr(cmd, call_open, aliases, overrides);
        } else {
            let effective_exe = executable_arg.and_then(|exe_tokens| {
                let elem = extract_executable_elem(exe_tokens);
                resolve_argv_elem_str(&elem, aliases)
                    .is_some()
                    .then_some(elem)
            });
            let mut cmd_elems_opt = if is_list_or_tuple {
                Some(extract_argv_list(&cmd[1..cmd.len() - 1]))
            } else if let [NsToken::Ident(name)] = cmd {
                aliases.argvs.get(name).cloned()
            } else {
                None
            };
            if let Some(ref mut cmd_elems) = cmd_elems_opt {
                if let Some(exe) = effective_exe {
                    if cmd_elems.is_empty() {
                        cmd_elems.push(exe);
                    } else {
                        cmd_elems[0] = exe;
                    }
                }
                inspect_direct_argv(cmd_elems, call_open, aliases, overrides, inline_depth);
            }
        }
        return;
    }

    // 3. JS/Node `child_process` dual-mode sinks (`spawn`, `spawnSync`, `execFile`, `execFileSync`).
    if matches!(callee, "spawn" | "spawnSync" | "execFile" | "execFileSync") {
        let file_arg = args[0];
        let mut rest_elems: Vec<ArgvElem> = Vec::new();
        let mut shell_enabled = false;

        for extra in &args[1..] {
            if extra.len() >= 2
                && extra[0] == NsToken::Punct('[')
                && matching_close(extra, 0) == Some(extra.len() - 1)
            {
                rest_elems = extract_argv_list(&extra[1..extra.len() - 1]);
            } else if js_options_has_shell(extra) {
                shell_enabled = true;
            }
        }

        if shell_enabled {
            let mut joined = String::new();
            if let Some(s) = resolve_argv_elem_str(&extract_argv_elem(file_arg), aliases) {
                joined.push_str(s);
            }
            for elem in &rest_elems {
                if let Some(s) = resolve_argv_elem_str(elem, aliases) {
                    if !joined.is_empty() {
                        joined.push(' ');
                    }
                    joined.push_str(s);
                }
            }
            if joined.is_empty() {
                inspect_shell_arg_expr(file_arg, call_open, aliases, overrides);
            } else {
                push_shell_overrides(&joined, call_open, overrides);
            }
        } else {
            let mut cmd_elems = Vec::with_capacity(1 + rest_elems.len());
            cmd_elems.push(extract_argv_elem(file_arg));
            cmd_elems.extend(rest_elems);
            inspect_direct_argv(&cmd_elems, call_open, aliases, overrides, inline_depth);
        }
        return;
    }

    // 4. Ruby / Perl dual-mode sinks (`system`, `open3`, `capture3`, `capture2`, `capture2e`, `popen3`, `popen2`).
    let mut cmd_args: Vec<&[NsToken]> = Vec::new();
    for (i, arg) in args.iter().enumerate() {
        let is_hash = arg.len() >= 2
            && arg[0] == NsToken::Punct('{')
            && matching_close(arg, 0) == Some(arg.len() - 1);
        let is_kw = arg.len() >= 2 && matches!(arg[1], NsToken::Punct(':') | NsToken::FatArrow);
        if (i == 0 && is_hash) || is_kw || (i + 1 == args.len() && is_hash && !cmd_args.is_empty())
        {
            continue;
        }
        cmd_args.push(arg);
    }

    if cmd_args.len() == 1 {
        let only = cmd_args[0];
        if only.len() >= 2
            && only[0] == NsToken::Punct('[')
            && matching_close(only, 0) == Some(only.len() - 1)
        {
            let cmd_elems = extract_argv_list(&only[1..only.len() - 1]);
            inspect_direct_argv(&cmd_elems, call_open, aliases, overrides, inline_depth);
        } else {
            inspect_shell_arg_expr(only, call_open, aliases, overrides);
        }
    } else if cmd_args.len() >= 2 {
        let mut cmd_elems = Vec::with_capacity(cmd_args.len());
        for (i, arg) in cmd_args.iter().enumerate() {
            // Ruby allows `[cmdname, argv0]` as the first element of a direct argv call.
            if i == 0
                && arg.len() >= 2
                && arg[0] == NsToken::Punct('[')
                && matching_close(arg, 0) == Some(arg.len() - 1)
            {
                let pair = extract_argv_list(&arg[1..arg.len() - 1]);
                cmd_elems.push(pair.into_iter().next().unwrap_or(ArgvElem::Other));
            } else {
                cmd_elems.push(extract_argv_elem(arg));
            }
        }
        inspect_direct_argv(&cmd_elems, call_open, aliases, overrides, inline_depth);
    }
}

/// Whether `path` has a conventional test-file filename (not merely inside a
/// `tests/` folder).
pub(super) fn is_test_file_path(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    if let Some(stem) = lower.strip_suffix(".py") {
        return (stem.starts_with("test_") && stem.len() > "test_".len())
            || (stem.ends_with("_test") && stem.len() > "_test".len());
    }
    if let Some(stem) = lower
        .strip_suffix(".sh")
        .or_else(|| lower.strip_suffix(".bash"))
    {
        return (stem.starts_with("test_") && stem.len() > "test_".len())
            || (stem.starts_with("test-") && stem.len() > "test-".len())
            || (stem.ends_with("_test") && stem.len() > "_test".len())
            || (stem.ends_with("-test") && stem.len() > "-test".len());
    }
    if lower.strip_suffix(".bats").is_some_and(|s| !s.is_empty()) {
        return true;
    }
    for suffix in [
        ".test.js",
        ".spec.js",
        ".test.mjs",
        ".spec.mjs",
        ".test.cjs",
        ".spec.cjs",
        ".test.ts",
        ".spec.ts",
    ] {
        if lower.strip_suffix(suffix).is_some_and(|s| !s.is_empty()) {
            return true;
        }
    }
    if let Some(stem) = lower.strip_suffix(".rb") {
        return (stem.starts_with("test_") && stem.len() > "test_".len())
            || (stem.ends_with("_test") && stem.len() > "_test".len())
            || (stem.ends_with("_spec") && stem.len() > "_spec".len());
    }
    lower.strip_suffix(".t").is_some_and(|s| !s.is_empty())
}

fn has_non_shell_test_structure(lang: NonShellLang, tokens: &[NsToken]) -> bool {
    match lang {
        NonShellLang::Python => {
            for idx in 0..tokens.len() {
                match &tokens[idx] {
                    NsToken::Ident(w) if w == "def" => {
                        if let Some(n) = next_non_nl(tokens, idx + 1) {
                            if matches!(&tokens[n], NsToken::Ident(fn_name) if fn_name.starts_with("test_"))
                            {
                                return true;
                            }
                        }
                    }
                    NsToken::Ident(w) if w == "TestCase" => return true,
                    _ => {}
                }
            }
            false
        }
        NonShellLang::JavaScript => tokens.windows(2).any(|w| {
            matches!(&w[0], NsToken::Ident(n) if matches!(n.as_str(), "test" | "it" | "describe"))
                && w[1] == NsToken::Punct('(')
        }),
        NonShellLang::Ruby => {
            for idx in 0..tokens.len() {
                match &tokens[idx] {
                    NsToken::Ident(w) if w == "def" => {
                        if let Some(n) = next_non_nl(tokens, idx + 1) {
                            if matches!(&tokens[n], NsToken::Ident(fn_name) if fn_name.starts_with("test_"))
                            {
                                return true;
                            }
                        }
                    }
                    NsToken::Ident(w) if matches!(w.as_str(), "RSpec" | "Minitest") => return true,
                    _ => {}
                }
            }
            false
        }
        NonShellLang::Perl => tokens.windows(2).any(|w| {
            matches!(&w[0], NsToken::Ident(n) if matches!(n.as_str(), "ok" | "is" | "subtest"))
                && w[1] == NsToken::Punct('(')
        }),
        NonShellLang::Other => false,
    }
}

fn is_safe_relative_path_segment(s: &str) -> bool {
    if s.is_empty()
        || s.starts_with(['/', '\\', '~'])
        || s.as_bytes().get(1) == Some(&b':')
        || s.contains(['$', '`', '\n', '\r', '\0'])
    {
        return false;
    }
    !s.split(['/', '\\']).any(|part| part == "..")
}

fn is_safe_single_component_name(s: &str) -> bool {
    !s.is_empty() && !s.contains(['/', '\\', '$', '`', '\n', '\r', '\0']) && s != "." && s != ".."
}

fn is_null_literal(s: &str) -> bool {
    s.is_empty() || s == "/dev/null" || s.eq_ignore_ascii_case("nul")
}

/// Unwrap outer parentheses and benign path-to-string wrappers
/// (`str(...)`, `os.fspath(...)`, `Path(...)`, `pathlib.Path(...)`).
fn unwrap_value_wrappers(mut expr: &[NsToken]) -> &[NsToken] {
    loop {
        expr = trim_newlines(expr);
        if expr.len() >= 2
            && expr.first() == Some(&NsToken::Punct('('))
            && matching_close(expr, 0) == Some(expr.len() - 1)
        {
            expr = &expr[1..expr.len() - 1];
            continue;
        }
        // `str(x)`, `Path(x)`, `fspath(x)`
        if expr.len() >= 4
            && matches!(&expr[0], NsToken::Ident(n) if matches!(n.as_str(), "str" | "Path" | "fspath"))
            && expr[1] == NsToken::Punct('(')
            && matching_close(expr, 1) == Some(expr.len() - 1)
        {
            expr = &expr[2..expr.len() - 1];
            continue;
        }
        // `os.fspath(x)`, `pathlib.Path(x)`
        if expr.len() >= 6
            && matches!(&expr[0], NsToken::Ident(m) if matches!(m.as_str(), "os" | "pathlib"))
            && expr[1] == NsToken::Punct('.')
            && matches!(&expr[2], NsToken::Ident(f) if matches!(f.as_str(), "fspath" | "Path"))
            && expr[3] == NsToken::Punct('(')
            && matching_close(expr, 3) == Some(expr.len() - 1)
        {
            expr = &expr[4..expr.len() - 1];
            continue;
        }
        break;
    }
    expr
}

fn is_safe_temp_base(expr: &[NsToken], temp_path_vars: &HashSet<String>) -> bool {
    let expr = unwrap_value_wrappers(expr);
    if expr.len() == 1 {
        return matches!(&expr[0], NsToken::Ident(v) if temp_path_vars.contains(v));
    }
    if expr.len() == 3
        && matches!(&expr[0], NsToken::Ident(v) if temp_path_vars.contains(v))
        && expr[1] == NsToken::Punct('.')
        && matches!(&expr[2], NsToken::Ident(attr) if attr == "name")
    {
        return true;
    }
    if expr.len() == 5
        && matches!(&expr[0], NsToken::Ident(v) if temp_path_vars.contains(v))
        && expr[1] == NsToken::Punct('.')
        && matches!(&expr[2], NsToken::Ident(m) if matches!(m.as_str(), "as_posix" | "resolve"))
        && expr[3] == NsToken::Punct('(')
        && expr[4] == NsToken::Punct(')')
    {
        return true;
    }
    false
}

/// Whether `expr` is strictly a standalone call to a recognized temporary
/// directory constructor whose parent directory is not redirected outside
/// system temp / known `temp_path_vars`.
fn is_strict_temp_creation_call(
    expr: &[NsToken],
    temp_path_vars: &HashSet<String>,
    pytest_factories: &HashSet<String>,
) -> bool {
    let expr = unwrap_value_wrappers(expr);
    let Some(open) = expr.iter().position(|t| *t == NsToken::Punct('(')) else {
        return false;
    };
    if matching_close(expr, open) != Some(expr.len() - 1) {
        return false;
    }
    let prefix = &expr[..open];
    let args: Vec<&[NsToken]> =
        split_top_level(&expr[open + 1..expr.len() - 1], &NsToken::Punct(','))
            .into_iter()
            .map(trim_newlines)
            .filter(|a| !a.is_empty())
            .collect();

    // Python `tempfile.TemporaryDirectory(...)` / `TemporaryDirectory(...)` /
    // `tempfile.mkdtemp(...)` / `mkdtemp(...)`
    let is_py_tempdir = matches!(
        prefix,
        [NsToken::Ident(f)] if matches!(f.as_str(), "TemporaryDirectory" | "mkdtemp")
    ) || matches!(
        prefix,
        [NsToken::Ident(m), NsToken::Punct('.'), NsToken::Ident(f)]
            if m == "tempfile" && matches!(f.as_str(), "TemporaryDirectory" | "mkdtemp")
    );
    if is_py_tempdir {
        let mut pos_count = 0usize;
        for arg in args {
            if matches!(arg.first(), Some(NsToken::Punct('*'))) {
                return false;
            }
            if arg.len() >= 3 && arg[1] == NsToken::Punct('=') {
                let NsToken::Ident(k) = &arg[0] else {
                    return false;
                };
                let rhs = trim_newlines(&arg[2..]);
                match k.as_str() {
                    "prefix" | "suffix" => {
                        if !is_none_or_safe_component_literal(rhs) {
                            return false;
                        }
                    }
                    "ignore_cleanup_errors" | "delete" => {
                        if !matches!(rhs, [NsToken::Ident(b)] if matches!(b.as_str(), "True" | "False" | "None"))
                        {
                            return false;
                        }
                    }
                    "dir" => {
                        if !is_none_or_safe_temp_dir(rhs, temp_path_vars) {
                            return false;
                        }
                    }
                    _ => return false,
                }
            } else {
                // Positional signature: (suffix=None, prefix=None, dir=None)
                match pos_count {
                    0 | 1 => {
                        if !is_none_or_safe_component_literal(arg) {
                            return false;
                        }
                    }
                    2 => {
                        if !is_none_or_safe_temp_dir(arg, temp_path_vars) {
                            return false;
                        }
                    }
                    _ => return false,
                }
                pos_count += 1;
            }
        }
        return true;
    }

    // pytest `tmp_path_factory.mktemp("name")` (only when declared as a `test_*` fixture and never reassigned)
    if let [NsToken::Ident(factory), NsToken::Punct('.'), NsToken::Ident(method)] = prefix {
        if factory == "tmp_path_factory"
            && pytest_factories.contains(factory)
            && method == "mktemp"
            && !args.is_empty()
        {
            return is_safe_segment_expr(args[0]);
        }
    }

    // Node `fs.mkdtempSync(path.join(os.tmpdir(), "prefix-"))`
    let is_node_mkdtemp = matches!(prefix, [NsToken::Ident(f)] if f == "mkdtempSync")
        || matches!(
            prefix,
            [NsToken::Ident(m), NsToken::Punct('.'), NsToken::Ident(f)]
                if m == "fs" && f == "mkdtempSync"
        );
    if is_node_mkdtemp && args.len() == 1 {
        return is_node_os_tmpdir_prefix(args[0]);
    }

    // Ruby `Dir.mktmpdir` / `Dir.mktmpdir("prefix")`
    if let [NsToken::Ident(cls), NsToken::Punct('.'), NsToken::Ident(m)] = prefix {
        if cls == "Dir" && m == "mktmpdir" {
            return args.is_empty()
                || (args.len() == 1 && is_none_or_safe_component_literal(args[0]));
        }
    }

    false
}

fn is_none_or_safe_component_literal(expr: &[NsToken]) -> bool {
    let expr = trim_newlines(expr);
    matches!(expr, [NsToken::Ident(n)] if n == "None")
        || matches!(
            expr,
            [NsToken::Str {
                value,
                is_fstring: false,
                is_backtick: false,
            }] if value.is_empty() || is_safe_single_component_name(value)
        )
}

fn is_none_or_safe_temp_dir(expr: &[NsToken], temp_path_vars: &HashSet<String>) -> bool {
    let expr = trim_newlines(expr);
    matches!(expr, [NsToken::Ident(n)] if n == "None")
        || is_safe_temp_path_expr(expr, temp_path_vars)
}

fn is_node_os_tmpdir_prefix(expr: &[NsToken]) -> bool {
    let expr = unwrap_value_wrappers(expr);
    let Some(open) = expr.iter().position(|t| *t == NsToken::Punct('(')) else {
        return false;
    };
    if matching_close(expr, open) != Some(expr.len() - 1) {
        return false;
    }
    let prefix = &expr[..open];
    let is_path_join = matches!(
        prefix,
        [NsToken::Ident(m), NsToken::Punct('.'), NsToken::Ident(f)]
            if m == "path" && f == "join"
    );
    if !is_path_join {
        return false;
    }
    let args = split_top_level(&expr[open + 1..expr.len() - 1], &NsToken::Punct(','));
    if args.len() != 2 {
        return false;
    }
    let is_os_tmpdir = matches!(
        trim_newlines(args[0]),
        [
            NsToken::Ident(m),
            NsToken::Punct('.'),
            NsToken::Ident(f),
            NsToken::Punct('('),
            NsToken::Punct(')')
        ] if m == "os" && f == "tmpdir"
    );
    is_os_tmpdir && is_safe_segment_expr(args[1])
}

/// Whether `expr` is provably a path inside a test-created temporary directory
/// (NEVER a null literal like `""` or `os.devnull`) with no `..` traversal.
fn is_safe_temp_path_expr(expr: &[NsToken], temp_path_vars: &HashSet<String>) -> bool {
    let expr = unwrap_value_wrappers(expr);
    if expr.is_empty() {
        return false;
    }

    if let Some((if_pos, else_pos)) = find_top_level_ternary(expr) {
        return is_safe_temp_path_expr(&expr[..if_pos], temp_path_vars)
            && is_safe_temp_path_expr(&expr[else_pos + 1..], temp_path_vars);
    }

    if expr.len() == 1 {
        if let NsToken::Str {
            value,
            is_fstring: true,
            is_backtick: false,
        } = &expr[0]
        {
            return is_safe_fstring_temp_path(value, temp_path_vars);
        }
    }

    if is_safe_temp_base(expr, temp_path_vars) {
        return true;
    }

    // `Path` `/` join chain: `<base> / "seg1" [/ "seg2" ...]`
    let slash_parts = split_top_level(expr, &NsToken::Punct('/'));
    if slash_parts.len() >= 2 {
        return is_safe_temp_base(slash_parts[0], temp_path_vars)
            && slash_parts[1..]
                .iter()
                .all(|part| is_safe_segment_expr(part));
    }

    // String concatenation `<base> + "/gitconfig"`
    let plus_parts = split_top_level(expr, &NsToken::Punct('+'));
    if plus_parts.len() == 2 && is_safe_temp_base(plus_parts[0], temp_path_vars) {
        let suffix = unwrap_value_wrappers(plus_parts[1]);
        if suffix.len() == 1 {
            if let NsToken::Str {
                value,
                is_fstring: false,
                is_backtick: false,
            } = &suffix[0]
            {
                if let Some(rest) = value.strip_prefix(['/', '\\']) {
                    return is_safe_relative_path_segment(rest);
                }
            }
        }
    }

    is_safe_join_call(expr, temp_path_vars)
}

/// Whether `expr` is provably either the null device (`os.devnull`, `/dev/null`,
/// `NUL`, empty), a variable proven to hold null/temp, or a path inside a
/// test-created temporary directory with no `..` traversal.
fn is_safe_null_or_temp_expr(
    expr: &[NsToken],
    temp_path_vars: &HashSet<String>,
    safe_value_vars: &HashSet<String>,
) -> bool {
    let expr = unwrap_value_wrappers(expr);
    if expr.is_empty() {
        return false;
    }

    if let Some((if_pos, else_pos)) = find_top_level_ternary(expr) {
        return is_safe_null_or_temp_expr(&expr[..if_pos], temp_path_vars, safe_value_vars)
            && is_safe_null_or_temp_expr(&expr[else_pos + 1..], temp_path_vars, safe_value_vars);
    }

    // 1. Null device constants/literals.
    if let [NsToken::Str {
        value,
        is_fstring: false,
        is_backtick: false,
    }] = expr
    {
        if is_null_literal(value) {
            return true;
        }
    }
    if expr.len() == 3
        && expr[0] == NsToken::Ident("os".to_string())
        && expr[1] == NsToken::Punct('.')
        && expr[2] == NsToken::Ident("devnull".to_string())
    {
        return true;
    }
    if expr.len() == 4
        && expr[0] == NsToken::Ident("File".to_string())
        && expr[1] == NsToken::Punct(':')
        && expr[2] == NsToken::Punct(':')
        && expr[3] == NsToken::Ident("NULL".to_string())
    {
        return true;
    }

    // 2. Variable already proven to hold a safe null-or-temp value.
    if let [NsToken::Ident(v)] = expr {
        if safe_value_vars.contains(v) {
            return true;
        }
    }

    // 3. Path derived from a test-created temp directory.
    is_safe_temp_path_expr(expr, temp_path_vars)
}

fn is_safe_segment_expr(part: &[NsToken]) -> bool {
    let part = unwrap_value_wrappers(part);
    part.len() == 1
        && matches!(
            &part[0],
            NsToken::Str {
                value,
                is_fstring: false,
                is_backtick: false
            } if is_safe_relative_path_segment(value)
        )
}

fn is_safe_join_call(expr: &[NsToken], temp_path_vars: &HashSet<String>) -> bool {
    let Some(open) = expr.iter().position(|t| *t == NsToken::Punct('(')) else {
        return false;
    };
    if matching_close(expr, open) != Some(expr.len() - 1) {
        return false;
    }
    let prefix = &expr[..open];
    let args = split_top_level(&expr[open + 1..expr.len() - 1], &NsToken::Punct(','));
    let is_os_path_join = prefix.len() == 5
        && prefix[0] == NsToken::Ident("os".to_string())
        && prefix[1] == NsToken::Punct('.')
        && prefix[2] == NsToken::Ident("path".to_string())
        && prefix[3] == NsToken::Punct('.')
        && prefix[4] == NsToken::Ident("join".to_string());
    let is_path_join = prefix.len() == 3
        && prefix[0] == NsToken::Ident("path".to_string())
        && prefix[1] == NsToken::Punct('.')
        && prefix[2] == NsToken::Ident("join".to_string());
    if (is_os_path_join || is_path_join) && !args.is_empty() {
        return is_safe_temp_base(args[0], temp_path_vars)
            && args[1..].iter().all(|arg| is_safe_segment_expr(arg));
    }
    if prefix.len() >= 3
        && prefix[prefix.len() - 2] == NsToken::Punct('.')
        && matches!(
            &prefix[prefix.len() - 1],
            NsToken::Ident(m) if matches!(m.as_str(), "join" | "joinpath")
        )
    {
        let base = &prefix[..prefix.len() - 2];
        return is_safe_temp_base(base, temp_path_vars)
            && args.iter().all(|arg| is_safe_segment_expr(arg));
    }
    false
}

fn is_safe_fstring_temp_path(template: &str, temp_path_vars: &HashSet<String>) -> bool {
    let Some(rest) = template.strip_prefix('{') else {
        return false;
    };
    let Some((var, after)) = rest.split_once('}') else {
        return false;
    };
    if !temp_path_vars.contains(var.trim_ascii()) {
        return false;
    }
    if after.contains('{') || after.contains('}') {
        return false;
    }
    if after.is_empty() {
        return true;
    }
    after
        .strip_prefix(['/', '\\'])
        .is_some_and(is_safe_relative_path_segment)
}

fn find_top_level_ternary(expr: &[NsToken]) -> Option<(usize, usize)> {
    let mut depth = 0usize;
    let mut if_pos = None;
    for (idx, tok) in expr.iter().enumerate() {
        match tok {
            NsToken::Punct('(' | '[' | '{') => depth += 1,
            NsToken::Punct(')' | ']' | '}') => depth = depth.saturating_sub(1),
            NsToken::Ident(w) if depth == 0 && w == "if" && if_pos.is_none() => {
                if_pos = Some(idx);
            }
            NsToken::Ident(w) if depth == 0 && w == "else" => {
                if let Some(ip) = if_pos {
                    return Some((ip, idx));
                }
            }
            _ => {}
        }
    }
    None
}

fn split_top_level<'a>(expr: &'a [NsToken], sep: &NsToken) -> Vec<&'a [NsToken]> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (idx, tok) in expr.iter().enumerate() {
        match tok {
            NsToken::Punct('(' | '[' | '{') => depth += 1,
            NsToken::Punct(')' | ']' | '}') => depth = depth.saturating_sub(1),
            _ if depth == 0 && tok == sep => {
                parts.push(&expr[start..idx]);
                start = idx + 1;
            }
            _ => {}
        }
    }
    if start < expr.len() {
        parts.push(&expr[start..]);
    }
    parts
}

#[derive(Debug, Clone)]
enum VarWrite {
    PytestTempFixture,
    WithContext(Vec<NsToken>),
    Assign(Vec<NsToken>),
    NonTestParam(String, usize),
    Opaque,
}

type HelperDef = (String, Vec<String>, bool);

/// Collect variables with proven temporary-directory provenance (`temp_path_vars`)
/// and proven null-or-temp config values (`safe_value_vars`, a superset of
/// `temp_path_vars`) via a monotone fixed-point: a variable enters either set
/// ONLY when EVERY write site across the script is proven safe.
#[allow(clippy::too_many_lines)]
fn collect_non_shell_temp_vars(tokens: &[NsToken]) -> (HashSet<String>, HashSet<String>) {
    let (var_writes, helper_defs, pytest_factories) = collect_non_shell_var_writes(tokens);

    let mut temp_path_vars: HashSet<String> = HashSet::new();
    let mut safe_value_vars: HashSet<String> = HashSet::new();

    for _ in 0..6 {
        let mut changed = false;
        let mut promoted_temp: HashSet<(String, usize)> = HashSet::new();
        let mut promoted_val: HashSet<(String, usize)> = HashSet::new();

        for (fn_name, params, is_method) in &helper_defs {
            let (pt, pv) = promote_safe_helper_params(
                tokens,
                fn_name,
                params,
                *is_method,
                &temp_path_vars,
                &safe_value_vars,
            );
            for p_idx in pt {
                promoted_temp.insert((fn_name.clone(), p_idx));
            }
            for p_idx in pv {
                promoted_val.insert((fn_name.clone(), p_idx));
            }
        }

        for (var, writes) in &var_writes {
            if writes.is_empty() {
                continue;
            }
            if !temp_path_vars.contains(var) {
                let all_temp = writes.iter().all(|w| match w {
                    VarWrite::PytestTempFixture => true,
                    VarWrite::WithContext(ctx) => {
                        is_strict_temp_creation_call(ctx, &temp_path_vars, &pytest_factories)
                    }
                    VarWrite::Assign(rhs) => {
                        is_strict_temp_creation_call(rhs, &temp_path_vars, &pytest_factories)
                            || is_safe_temp_path_expr(rhs, &temp_path_vars)
                    }
                    VarWrite::NonTestParam(fn_name, p_idx) => {
                        promoted_temp.contains(&(fn_name.clone(), *p_idx))
                    }
                    VarWrite::Opaque => false,
                });
                if all_temp {
                    temp_path_vars.insert(var.clone());
                    safe_value_vars.insert(var.clone());
                    changed = true;
                }
            }
            if !safe_value_vars.contains(var) {
                let all_safe_val = writes.iter().all(|w| match w {
                    VarWrite::PytestTempFixture => true,
                    VarWrite::WithContext(ctx) => {
                        is_strict_temp_creation_call(ctx, &temp_path_vars, &pytest_factories)
                    }
                    VarWrite::Assign(rhs) => {
                        is_strict_temp_creation_call(rhs, &temp_path_vars, &pytest_factories)
                            || is_safe_null_or_temp_expr(rhs, &temp_path_vars, &safe_value_vars)
                    }
                    VarWrite::NonTestParam(fn_name, p_idx) => {
                        promoted_val.contains(&(fn_name.clone(), *p_idx))
                    }
                    VarWrite::Opaque => false,
                });
                if all_safe_val {
                    safe_value_vars.insert(var.clone());
                    changed = true;
                }
            }
        }

        if !changed {
            break;
        }
    }

    (temp_path_vars, safe_value_vars)
}

#[allow(clippy::too_many_lines)]
fn collect_non_shell_var_writes(
    tokens: &[NsToken],
) -> (
    HashMap<String, Vec<VarWrite>>,
    Vec<HelperDef>,
    HashSet<String>,
) {
    let mut writes: HashMap<String, Vec<VarWrite>> = HashMap::new();
    let mut helper_defs: Vec<HelperDef> = Vec::new();
    let mut helper_counts: HashMap<String, usize> = HashMap::new();
    let mut pytest_factories: HashSet<String> = HashSet::new();
    let mut paren_or_bracket_depth = 0usize;

    for idx in 0..tokens.len() {
        match &tokens[idx] {
            NsToken::Punct('(' | '[') => {
                paren_or_bracket_depth += 1;
            }
            NsToken::Punct(')' | ']') => {
                paren_or_bracket_depth = paren_or_bracket_depth.saturating_sub(1);
            }
            NsToken::Ident(w) if w == "def" => {
                let Some(name_idx) = next_non_nl(tokens, idx + 1) else {
                    continue;
                };
                let NsToken::Ident(fn_name) = &tokens[name_idx] else {
                    continue;
                };
                let Some(open) = next_non_nl(tokens, name_idx + 1) else {
                    continue;
                };
                if tokens[open] != NsToken::Punct('(') {
                    continue;
                }
                let Some(close) = matching_close(tokens, open) else {
                    continue;
                };
                let params = parse_python_param_names(&tokens[open + 1..close]);
                if fn_name.starts_with("test_") {
                    for p in &params {
                        if matches!(p.as_str(), "tmp_path" | "tmpdir") {
                            writes
                                .entry(p.clone())
                                .or_default()
                                .push(VarWrite::PytestTempFixture);
                        } else if p == "tmp_path_factory" {
                            pytest_factories.insert(p.clone());
                        }
                    }
                } else {
                    *helper_counts.entry(fn_name.clone()).or_default() += 1;
                    let is_method = params
                        .first()
                        .is_some_and(|p| matches!(p.as_str(), "self" | "cls"));
                    for (p_idx, p) in params.iter().enumerate() {
                        if !matches!(p.as_str(), "self" | "cls") {
                            writes
                                .entry(p.clone())
                                .or_default()
                                .push(VarWrite::NonTestParam(fn_name.clone(), p_idx));
                        }
                    }
                    helper_defs.push((fn_name.clone(), params, is_method));
                }
            }
            NsToken::Ident(w) if w == "with" => {
                // Collect header up to top-level `:` or newline.
                let mut cur = idx + 1;
                let mut depth = 0usize;
                while cur < tokens.len() {
                    match &tokens[cur] {
                        NsToken::Punct('(' | '[' | '{') => depth += 1,
                        NsToken::Punct(')' | ']' | '}') => depth = depth.saturating_sub(1),
                        NsToken::Punct(':') | NsToken::Newline if depth == 0 => break,
                        _ => {}
                    }
                    cur += 1;
                }
                for item in split_top_level(&tokens[idx + 1..cur], &NsToken::Punct(',')) {
                    let item = trim_newlines(item);
                    let mut item_depth = 0usize;
                    let mut as_pos = None;
                    for (j, t) in item.iter().enumerate() {
                        match t {
                            NsToken::Punct('(' | '[' | '{') => item_depth += 1,
                            NsToken::Punct(')' | ']' | '}') => {
                                item_depth = item_depth.saturating_sub(1);
                            }
                            NsToken::Ident(k) if item_depth == 0 && k == "as" => {
                                as_pos = Some(j);
                                break;
                            }
                            _ => {}
                        }
                    }
                    if let Some(ap) = as_pos {
                        let ctx_expr = trim_newlines(&item[..ap]);
                        let target = trim_newlines(&item[ap + 1..]);
                        if let [NsToken::Ident(var)] = target {
                            writes
                                .entry(var.clone())
                                .or_default()
                                .push(VarWrite::WithContext(ctx_expr.to_vec()));
                        } else {
                            for tok in target {
                                if let NsToken::Ident(var) = tok {
                                    writes
                                        .entry(var.clone())
                                        .or_default()
                                        .push(VarWrite::Opaque);
                                }
                            }
                        }
                    }
                }
            }
            NsToken::Ident(w) if w == "for" => {
                // Mark loop targets before `in` as opaque.
                let mut cur = idx + 1;
                while cur < tokens.len() {
                    match &tokens[cur] {
                        NsToken::Ident(k) if k == "in" => break,
                        NsToken::Newline | NsToken::Punct(';' | ':') => break,
                        NsToken::Ident(var) => {
                            writes
                                .entry(var.clone())
                                .or_default()
                                .push(VarWrite::Opaque);
                        }
                        _ => {}
                    }
                    cur += 1;
                }
            }
            NsToken::PipeEq | NsToken::ColonEq => {
                if let Some(lhs) = prev_non_nl(tokens, idx) {
                    if let NsToken::Ident(var) = &tokens[lhs] {
                        writes
                            .entry(var.clone())
                            .or_default()
                            .push(VarWrite::Opaque);
                    }
                }
            }
            NsToken::Punct('=') if paren_or_bracket_depth == 0 => {
                let Some(lhs) = prev_non_nl(tokens, idx) else {
                    continue;
                };
                // Augmented assignments (`+=`, `-=`, `/=`, `*=`).
                if matches!(tokens[lhs], NsToken::Punct('+' | '-' | '/' | '*')) {
                    if let Some(var_idx) = prev_non_nl(tokens, lhs) {
                        if let NsToken::Ident(var) = &tokens[var_idx] {
                            writes
                                .entry(var.clone())
                                .or_default()
                                .push(VarWrite::Opaque);
                        }
                    }
                    continue;
                }
                // Scan backward to the start of the statement to handle
                // Python type-annotated assignments (`cfg: Path = ...`) and
                // multi-target unpacking (`a, b = ...`).
                let mut stmt_start = idx;
                while stmt_start > 0 {
                    if matches!(
                        tokens[stmt_start - 1],
                        NsToken::Newline | NsToken::Punct(';' | '{' | '}')
                    ) {
                        break;
                    }
                    stmt_start -= 1;
                }
                let lhs_slice = trim_newlines(&tokens[stmt_start..idx]);
                // Strip leading declaration keywords (`const`, `let`, `var`, `my`, `our`, `local`).
                let lhs_slice = if matches!(
                    lhs_slice.first(),
                    Some(NsToken::Ident(k))
                        if matches!(k.as_str(), "const" | "let" | "var" | "my" | "our" | "local")
                ) {
                    &lhs_slice[1..]
                } else {
                    lhs_slice
                };
                // Python type-annotated assignment: `<var> : <Type> = <rhs>`
                let effective_lhs = if let Some(colon_pos) =
                    lhs_slice.iter().position(|t| *t == NsToken::Punct(':'))
                {
                    trim_newlines(&lhs_slice[..colon_pos])
                } else {
                    lhs_slice
                };

                if let [NsToken::Ident(var)] = effective_lhs {
                    let rhs = collect_expr_tokens(tokens, idx + 1);
                    writes
                        .entry(var.clone())
                        .or_default()
                        .push(VarWrite::Assign(rhs));
                } else if effective_lhs.contains(&NsToken::Punct(',')) {
                    for tok in effective_lhs {
                        if let NsToken::Ident(target_var) = tok {
                            writes
                                .entry(target_var.clone())
                                .or_default()
                                .push(VarWrite::Opaque);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    // Only keep uniquely defined helpers eligible for parameter promotion, and
    // drop any pytest factory name that was ever assigned/bound elsewhere.
    helper_defs.retain(|(name, _, _)| helper_counts.get(name).copied().unwrap_or(0) == 1);
    pytest_factories.retain(|f| !writes.contains_key(f));

    (writes, helper_defs, pytest_factories)
}

fn parse_python_param_names(param_tokens: &[NsToken]) -> Vec<String> {
    let mut out = Vec::new();
    for part in split_top_level(param_tokens, &NsToken::Punct(',')) {
        let mut idx = 0;
        while idx < part.len() && matches!(part[idx], NsToken::Newline | NsToken::Punct('*')) {
            idx += 1;
        }
        if let Some(NsToken::Ident(name)) = part.get(idx) {
            out.push(name.clone());
        }
    }
    out
}

fn extract_helper_call_arg<'a>(
    param_name: &str,
    param_idx: usize,
    is_method: bool,
    called_as_method: bool,
    args: &[&'a [NsToken]],
) -> Option<&'a [NsToken]> {
    let effective_pos = if is_method && called_as_method {
        param_idx.saturating_sub(1)
    } else {
        param_idx
    };
    for arg in args {
        let arg = trim_newlines(arg);
        if arg.len() >= 3
            && arg[0] == NsToken::Ident(param_name.to_string())
            && arg[1] == NsToken::Punct('=')
        {
            return Some(&arg[2..]);
        }
    }
    args.get(effective_pos)
        .map(|a| trim_newlines(a))
        .filter(|arg| !(arg.len() >= 2 && arg[1] == NsToken::Punct('=')))
}

/// Promote a helper function's parameters ONLY when the helper is defined once,
/// never passed around as a first-class value, called at least once with no
/// `*args`/`**kwargs`, and EVERY call passes a proven temp path (first list)
/// or proven null/temp value (second list).
fn promote_safe_helper_params(
    tokens: &[NsToken],
    fn_name: &str,
    params: &[String],
    is_method: bool,
    temp_path_vars: &HashSet<String>,
    safe_value_vars: &HashSet<String>,
) -> (Vec<usize>, Vec<usize>) {
    let mut call_sites: Vec<(bool, Vec<&[NsToken]>)> = Vec::new();
    for idx in 0..tokens.len() {
        let NsToken::Ident(name) = &tokens[idx] else {
            continue;
        };
        if name != fn_name {
            continue;
        }
        if prev_non_nl(tokens, idx).is_some_and(|p| tokens[p] == NsToken::Ident("def".to_string()))
        {
            continue;
        }
        let Some(open) = next_non_nl(tokens, idx + 1) else {
            return (Vec::new(), Vec::new());
        };
        if tokens[open] != NsToken::Punct('(') {
            // Referenced without calling (e.g. `map(helper, ...)`): refuse promotion.
            return (Vec::new(), Vec::new());
        }
        let Some(close) = matching_close(tokens, open) else {
            return (Vec::new(), Vec::new());
        };
        let called_as_method =
            prev_non_nl(tokens, idx).is_some_and(|p| tokens[p] == NsToken::Punct('.'));
        let args = split_top_level(&tokens[open + 1..close], &NsToken::Punct(','));
        // Any `*args` / `**kwargs` makes argument binding unverifiable.
        if args
            .iter()
            .any(|arg| matches!(trim_newlines(arg).first(), Some(NsToken::Punct('*'))))
        {
            return (Vec::new(), Vec::new());
        }
        call_sites.push((called_as_method, args));
    }

    if call_sites.is_empty() {
        return (Vec::new(), Vec::new());
    }

    let mut promoted_temp = Vec::new();
    let mut promoted_val = Vec::new();
    for (param_idx, param_name) in params.iter().enumerate() {
        if matches!(param_name.as_str(), "self" | "cls") {
            continue;
        }
        let all_temp = call_sites.iter().all(|(m, args)| {
            extract_helper_call_arg(param_name, param_idx, is_method, *m, args)
                .is_some_and(|arg| is_safe_temp_path_expr(arg, temp_path_vars))
        });
        let all_val = all_temp
            || call_sites.iter().all(|(m, args)| {
                extract_helper_call_arg(param_name, param_idx, is_method, *m, args).is_some_and(
                    |arg| is_safe_null_or_temp_expr(arg, temp_path_vars, safe_value_vars),
                )
            });
        if all_temp {
            promoted_temp.push(param_idx);
        }
        if all_val {
            promoted_val.push(param_idx);
        }
    }
    (promoted_temp, promoted_val)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExecCallKind {
    NonGitLiteral,
    Opaque,
    Git {
        targets_temp_dir: bool,
        is_isolated_repo_setup: bool,
    },
}

#[derive(Debug)]
struct AnalyzedExecCall {
    open: usize,
    kind: ExecCallKind,
    referenced_bindings: HashSet<String>,
}

impl AnalyzedExecCall {
    fn is_isolated_git(&self) -> bool {
        matches!(
            self.kind,
            ExecCallKind::Git {
                targets_temp_dir: true,
                ..
            }
        )
    }

    fn is_isolated_setup(&self) -> bool {
        matches!(
            self.kind,
            ExecCallKind::Git {
                is_isolated_repo_setup: true,
                ..
            }
        )
    }

    fn is_git_or_opaque(&self) -> bool {
        !matches!(self.kind, ExecCallKind::NonGitLiteral)
    }
}

fn collect_env_binding_aliases(tokens: &[NsToken]) -> HashMap<String, HashSet<String>> {
    let mut map: HashMap<String, HashSet<String>> = HashMap::new();
    let mut depth = 0usize;
    for idx in 0..tokens.len() {
        match &tokens[idx] {
            NsToken::Punct('(' | '[') => depth += 1,
            NsToken::Punct(')' | ']') => depth = depth.saturating_sub(1),
            NsToken::Punct('=') if depth == 0 => {
                let Some(lhs) = prev_non_nl(tokens, idx) else {
                    continue;
                };
                let NsToken::Ident(var) = &tokens[lhs] else {
                    continue;
                };
                if prev_non_nl(tokens, lhs).is_some_and(|p| tokens[p] == NsToken::Punct('.')) {
                    continue;
                }
                let rhs = collect_expr_tokens(tokens, idx + 1);
                let mut refs = HashSet::new();
                for tok in &rhs {
                    if let NsToken::Ident(id) = tok {
                        refs.insert(id.clone());
                    }
                }
                map.entry(var.clone()).or_default().extend(refs);
            }
            _ => {}
        }
    }
    map
}

fn expand_binding_refs(
    expr: &[NsToken],
    aliases: &HashMap<String, HashSet<String>>,
) -> HashSet<String> {
    let mut refs = HashSet::new();
    let mut worklist = Vec::new();
    for tok in expr {
        if let NsToken::Ident(id) = tok {
            if refs.insert(id.clone()) {
                worklist.push(id.clone());
            }
        }
    }
    while let Some(cur) = worklist.pop() {
        if let Some(nexts) = aliases.get(&cur) {
            for next in nexts {
                if refs.insert(next.clone()) {
                    worklist.push(next.clone());
                }
            }
        }
    }
    refs
}

fn extract_js_object_field<'a>(opt: &'a [NsToken], field: &str) -> Option<&'a [NsToken]> {
    let opt = trim_newlines(opt);
    if opt.len() < 2
        || opt[0] != NsToken::Punct('{')
        || matching_close(opt, 0) != Some(opt.len() - 1)
    {
        return None;
    }
    for entry in split_top_level(&opt[1..opt.len() - 1], &NsToken::Punct(',')) {
        let entry = trim_newlines(entry);
        if entry.len() >= 3 && entry[1] == NsToken::Punct(':') {
            let matches_key = matches!(&entry[0], NsToken::Ident(k) if k == field)
                || matches!(&entry[0], NsToken::Str { value, .. } if value == field);
            if matches_key {
                return Some(trim_newlines(&entry[2..]));
            }
        }
    }
    None
}

fn expr_is_git_prog(expr: &[NsToken]) -> bool {
    matches!(
        unwrap_value_wrappers(expr),
        [NsToken::Str {
            value,
            is_fstring: false,
            is_backtick: false,
        }] if {
            let t = value.trim_ascii();
            t == "git" || t.ends_with("/git") || t.ends_with("\\git")
        }
    )
}

fn expr_str_lit(expr: &[NsToken]) -> Option<&str> {
    match unwrap_value_wrappers(expr) {
        [NsToken::Str {
            value,
            is_fstring: false,
            is_backtick: false,
        }] => Some(value.as_str()),
        _ => None,
    }
}

fn is_git_core_worktree_config(kv: &str) -> bool {
    let key = kv.split_once('=').map_or(kv, |(k, _)| k).trim_ascii();
    key.eq_ignore_ascii_case("core.worktree")
}

fn is_known_git_global_flag(flag: &str) -> bool {
    if let Some(kv) = flag.strip_prefix("-c") {
        return !kv.is_empty() && !is_git_core_worktree_config(kv);
    }
    matches!(
        flag,
        "-p" | "--paginate"
            | "-P"
            | "--no-pager"
            | "--no-replace-objects"
            | "--no-lazy-fetch"
            | "--no-optional-locks"
            | "--no-advice"
            | "--literal-pathspecs"
            | "--no-literal-pathspecs"
            | "--glob-pathspecs"
            | "--noglob-pathspecs"
            | "--icase-pathspecs"
            | "--exec-path"
    ) || flag.starts_with("--config-env=")
        || flag.starts_with("--namespace=")
        || flag.starts_with("--super-prefix=")
        || flag.starts_with("--attr-source=")
        || flag.starts_with("--exec-path=")
}

fn is_known_git_init_flag(flag: &str) -> bool {
    matches!(flag, "-q" | "--quiet" | "--shared")
        || flag.starts_with("--shared=")
        || flag.starts_with("--initial-branch=")
        || flag.starts_with("--template=")
        || flag.starts_with("--object-format=")
        || flag.starts_with("--ref-format=")
        || (flag.starts_with("-b") && flag.len() > 2)
}

fn is_known_git_clone_flag(flag: &str) -> bool {
    if let Some(kv) = flag
        .strip_prefix("--config=")
        .or_else(|| flag.strip_prefix("-c").filter(|rest| !rest.is_empty()))
    {
        return !is_git_core_worktree_config(kv);
    }
    matches!(
        flag,
        "-q" | "--quiet"
            | "-v"
            | "--verbose"
            | "--progress"
            | "-n"
            | "--no-checkout"
            | "-l"
            | "--local"
            | "--no-hardlinks"
            | "-s"
            | "--shared"
            | "--dissociate"
            | "--single-branch"
            | "--no-single-branch"
            | "--no-tags"
            | "--shallow-submodules"
            | "--no-shallow-submodules"
            | "--remote-submodules"
            | "--no-remote-submodules"
            | "--sparse"
            | "--also-filter-submodules"
            | "--reject-shallow"
            | "--no-reject-shallow"
            | "--ipv4"
            | "-4"
            | "--ipv6"
            | "-6"
            | "--recurse-submodules"
            | "--recursive"
            | "--no-recurse-submodules"
    ) || flag.starts_with("--branch=")
        || (flag.starts_with("-b") && flag.len() > 2)
        || flag.starts_with("--origin=")
        || (flag.starts_with("-o") && flag.len() > 2)
        || flag.starts_with("--depth=")
        || flag.starts_with("--shallow-since=")
        || flag.starts_with("--shallow-exclude=")
        || flag.starts_with("--reference=")
        || flag.starts_with("--reference-if-able=")
        || flag.starts_with("--template=")
        || flag.starts_with("--upload-pack=")
        || (flag.starts_with("-u") && flag.len() > 2)
        || flag.starts_with("--filter=")
        || flag.starts_with("--bundle-uri=")
        || flag.starts_with("--jobs=")
        || (flag.starts_with("-j") && flag.len() > 2)
        || flag.starts_with("--server-option=")
        || flag.starts_with("--recurse-submodules=")
        || flag.starts_with("--revision=")
}

fn is_safe_shell_relative_segment(raw: &str) -> bool {
    let trimmed = raw.trim_ascii();
    if trimmed.is_empty() || trimmed.contains(['$', '`', '\n', '\r', '*', '?', '[', ']', '\\']) {
        return false;
    }
    let unquoted = trimmed
        .strip_prefix('"')
        .and_then(|r| r.strip_suffix('"'))
        .or_else(|| {
            trimmed
                .strip_prefix('\'')
                .and_then(|r| r.strip_suffix('\''))
        })
        .unwrap_or(trimmed);
    if unquoted.contains(['"', '\'']) || unquoted.starts_with('-') {
        return false;
    }
    is_safe_relative_path_segment(unquoted)
}

fn is_temp_or_cwd_segment_expr(
    expr: &[NsToken],
    cwd_temp: bool,
    temp_path_vars: &HashSet<String>,
) -> bool {
    is_safe_temp_path_expr(expr, temp_path_vars) || (cwd_temp && is_safe_segment_expr(expr))
}

fn is_shell_temp_or_cwd_segment(raw: &str, cwd_temp: bool, temp_vars: &HashSet<String>) -> bool {
    is_safe_shell_temp_path(raw, temp_vars) || (cwd_temp && is_safe_shell_relative_segment(raw))
}

/// Analyze a direct `git` argv slice (slices of token expressions for each
/// element starting at `git`) together with whether the call has a proven
/// temporary `cwd`. Returns `(targets_temp_dir, is_isolated_repo_setup)`.
#[allow(clippy::too_many_lines)]
fn analyze_git_argv_exprs(
    elems: &[&[NsToken]],
    has_temp_cwd: bool,
    temp_path_vars: &HashSet<String>,
) -> (bool, bool) {
    let mut cwd_temp = has_temp_cwd;
    let mut explicit_git_dir_temp = false;
    let mut explicit_work_tree_temp = false;
    let mut is_bare = false;
    let mut idx = 1usize;

    // Parse global `git` options before the subcommand. Every `-C`,
    // `--git-dir`, or `--work-tree` flag must stay inside `temp_path_vars`;
    // `--work-tree` alone never proves the effective Git directory.
    // Any untrusted, missing, or unresolvable option fails closed immediately.
    while idx < elems.len() {
        let Some(lit) = expr_str_lit(elems[idx]) else {
            return (false, false);
        };
        if lit == "-C" {
            let Some(dir_expr) = elems.get(idx + 1) else {
                return (false, false);
            };
            if is_safe_temp_path_expr(dir_expr, temp_path_vars) {
                cwd_temp = true;
            } else if cwd_temp && is_safe_segment_expr(dir_expr) {
                // Relative `-C` inside an already-proven temp dir stays inside it.
            } else {
                return (false, false);
            }
            idx += 2;
            continue;
        }
        if lit == "--git-dir" {
            let Some(dir_expr) = elems.get(idx + 1) else {
                return (false, false);
            };
            if !is_temp_or_cwd_segment_expr(dir_expr, cwd_temp, temp_path_vars) {
                return (false, false);
            }
            explicit_git_dir_temp = true;
            idx += 2;
            continue;
        }
        if let Some(dir_val) = lit.strip_prefix("--git-dir=") {
            if !(cwd_temp && is_safe_relative_path_segment(dir_val)) {
                return (false, false);
            }
            explicit_git_dir_temp = true;
            idx += 1;
            continue;
        }
        if lit == "--work-tree" {
            let Some(dir_expr) = elems.get(idx + 1) else {
                return (false, false);
            };
            if !is_temp_or_cwd_segment_expr(dir_expr, cwd_temp, temp_path_vars) {
                return (false, false);
            }
            explicit_work_tree_temp = true;
            idx += 2;
            continue;
        }
        if let Some(dir_val) = lit.strip_prefix("--work-tree=") {
            if !(cwd_temp && is_safe_relative_path_segment(dir_val)) {
                return (false, false);
            }
            explicit_work_tree_temp = true;
            idx += 1;
            continue;
        }
        if lit.starts_with("-C") && lit.len() > 2 {
            return (false, false);
        }
        if lit == "--bare" {
            is_bare = true;
            idx += 1;
            continue;
        }
        if lit == "-c" {
            let Some(val_expr) = elems.get(idx + 1) else {
                return (false, false);
            };
            if expr_str_lit(val_expr).is_some_and(is_git_core_worktree_config) {
                return (false, false);
            }
            idx += 2;
            continue;
        }
        if matches!(
            lit,
            "--namespace" | "--config-env" | "--super-prefix" | "--attr-source"
        ) {
            if idx + 1 >= elems.len() {
                return (false, false);
            }
            idx += 2;
            continue;
        }
        if lit.starts_with('-') {
            if !is_known_git_global_flag(lit) {
                return (false, false);
            }
            idx += 1;
            continue;
        }
        break;
    }

    let Some(subcmd) = elems.get(idx).and_then(|e| expr_str_lit(e)) else {
        return (false, false);
    };

    if subcmd == "init" {
        let mut at = idx + 1;
        let mut after_double_dash = false;
        let mut init_bare = is_bare;
        let mut separate_git_dir_temp = false;
        let mut dir_operand: Option<&[NsToken]> = None;
        while at < elems.len() {
            if !after_double_dash {
                if let Some(lit) = expr_str_lit(elems[at]) {
                    if lit == "--" {
                        after_double_dash = true;
                        at += 1;
                        continue;
                    }
                    if lit == "--bare" {
                        init_bare = true;
                        at += 1;
                        continue;
                    }
                    if lit == "--separate-git-dir" {
                        let Some(dir_expr) = elems.get(at + 1) else {
                            return (false, false);
                        };
                        if !is_temp_or_cwd_segment_expr(dir_expr, cwd_temp, temp_path_vars) {
                            return (false, false);
                        }
                        separate_git_dir_temp = true;
                        at += 2;
                        continue;
                    }
                    if let Some(dir_val) = lit.strip_prefix("--separate-git-dir=") {
                        if !(cwd_temp && is_safe_relative_path_segment(dir_val)) {
                            return (false, false);
                        }
                        separate_git_dir_temp = true;
                        at += 1;
                        continue;
                    }
                    if matches!(
                        lit,
                        "-b" | "--initial-branch"
                            | "--template"
                            | "--object-format"
                            | "--ref-format"
                    ) {
                        if at + 1 >= elems.len() {
                            return (false, false);
                        }
                        at += 2;
                        continue;
                    }
                    if lit.starts_with('-') {
                        if !is_known_git_init_flag(lit) {
                            return (false, false);
                        }
                        at += 1;
                        continue;
                    }
                } else if !is_safe_temp_path_expr(elems[at], temp_path_vars) {
                    return (false, false);
                }
            }
            if dir_operand.is_some() {
                return (false, false);
            }
            dir_operand = Some(elems[at]);
            at += 1;
        }
        let dest_temp = if let Some(dir_expr) = dir_operand {
            if !is_temp_or_cwd_segment_expr(dir_expr, cwd_temp, temp_path_vars) {
                return (false, false);
            }
            true
        } else {
            cwd_temp
        };
        let isolated = if separate_git_dir_temp {
            dest_temp
        } else if init_bare {
            explicit_git_dir_temp || dest_temp
        } else {
            dest_temp || (explicit_git_dir_temp && explicit_work_tree_temp)
        };
        return (isolated, isolated);
    }

    if subcmd == "clone" {
        let mut at = idx + 1;
        let mut after_double_dash = false;
        let mut clone_bare = is_bare;
        let mut separate_git_dir_temp = false;
        let mut positionals: Vec<&[NsToken]> = Vec::new();
        while at < elems.len() {
            if !after_double_dash {
                if let Some(lit) = expr_str_lit(elems[at]) {
                    if lit == "--" {
                        after_double_dash = true;
                        at += 1;
                        continue;
                    }
                    if matches!(lit, "--bare" | "--mirror") {
                        clone_bare = true;
                        at += 1;
                        continue;
                    }
                    if lit == "--separate-git-dir" {
                        let Some(dir_expr) = elems.get(at + 1) else {
                            return (false, false);
                        };
                        if !is_temp_or_cwd_segment_expr(dir_expr, cwd_temp, temp_path_vars) {
                            return (false, false);
                        }
                        separate_git_dir_temp = true;
                        at += 2;
                        continue;
                    }
                    if let Some(dir_val) = lit.strip_prefix("--separate-git-dir=") {
                        if !(cwd_temp && is_safe_relative_path_segment(dir_val)) {
                            return (false, false);
                        }
                        separate_git_dir_temp = true;
                        at += 1;
                        continue;
                    }
                    if matches!(lit, "-c" | "--config") {
                        let Some(val_expr) = elems.get(at + 1) else {
                            return (false, false);
                        };
                        if expr_str_lit(val_expr).is_some_and(is_git_core_worktree_config) {
                            return (false, false);
                        }
                        at += 2;
                        continue;
                    }
                    if matches!(
                        lit,
                        "-b" | "--branch"
                            | "-o"
                            | "--origin"
                            | "--depth"
                            | "--shallow-since"
                            | "--shallow-exclude"
                            | "--reference"
                            | "--reference-if-able"
                            | "--template"
                            | "-u"
                            | "--upload-pack"
                            | "--filter"
                            | "--bundle-uri"
                            | "-j"
                            | "--jobs"
                            | "--server-option"
                            | "--revision"
                    ) {
                        if at + 1 >= elems.len() {
                            return (false, false);
                        }
                        at += 2;
                        continue;
                    }
                    if lit.starts_with('-') {
                        if !is_known_git_clone_flag(lit) {
                            return (false, false);
                        }
                        at += 1;
                        continue;
                    }
                } else if !is_safe_temp_path_expr(elems[at], temp_path_vars) {
                    return (false, false);
                }
            }
            positionals.push(elems[at]);
            at += 1;
        }
        if positionals.is_empty() || positionals.len() > 2 {
            return (false, false);
        }
        let dest_temp = if let Some(dest) = positionals.get(1) {
            if !is_temp_or_cwd_segment_expr(dest, cwd_temp, temp_path_vars) {
                return (false, false);
            }
            true
        } else {
            cwd_temp
        };
        let git_dir_temp = separate_git_dir_temp || explicit_git_dir_temp || dest_temp;
        let work_tree_temp = clone_bare || explicit_work_tree_temp || dest_temp;
        let isolated = dest_temp && git_dir_temp && work_tree_temp;
        return (isolated, isolated);
    }

    let effective_git_dir_temp = explicit_git_dir_temp || cwd_temp;
    let effective_work_tree_temp = is_bare || explicit_work_tree_temp || cwd_temp;
    (effective_git_dir_temp && effective_work_tree_temp, false)
}

#[allow(clippy::too_many_lines)]
fn collect_non_shell_exec_calls(
    tokens: &[NsToken],
    lang: NonShellLang,
    temp_path_vars: &HashSet<String>,
    binding_aliases: &HashMap<String, HashSet<String>>,
) -> (Vec<AnalyzedExecCall>, HashSet<String>) {
    let mut calls = Vec::new();
    let mut promoted_to_process_wide = HashSet::new();

    for idx in 0..tokens.len() {
        if tokens[idx] != NsToken::Punct('(') {
            continue;
        }
        let Some(prev) = prev_non_nl(tokens, idx) else {
            continue;
        };
        let NsToken::Ident(callee) = &tokens[prev] else {
            continue;
        };
        let Some(close) = matching_close(tokens, idx) else {
            continue;
        };
        let inner = &tokens[idx + 1..close];
        let raw_args: Vec<&[NsToken]> = split_top_level(inner, &NsToken::Punct(','))
            .into_iter()
            .map(trim_newlines)
            .filter(|a| !a.is_empty())
            .collect();

        // Check `os.environ.update(env)` / `Object.assign(process.env, env)` so
        // local bindings merged into process env are treated as process-wide.
        if callee == "update" {
            if let Some(dot) = prev_non_nl(tokens, prev) {
                if tokens[dot] == NsToken::Punct('.') && is_process_env_receiver(tokens, dot) {
                    for arg in &raw_args {
                        promoted_to_process_wide.extend(expand_binding_refs(arg, binding_aliases));
                    }
                }
            }
        }
        if callee == "assign" && raw_args.len() >= 2 {
            let is_proc_env = matches!(
                raw_args[0],
                [NsToken::Ident(p), NsToken::Punct('.'), NsToken::Ident(e)]
                    if p == "process" && e == "env"
            );
            if is_proc_env {
                for arg in &raw_args[1..] {
                    promoted_to_process_wide.extend(expand_binding_refs(arg, binding_aliases));
                }
            }
        }

        // Recognize direct git library repo setup calls: `Repo.init(target)`,
        // `init_repository(target)`, `clone_from(src, target)`.
        if matches!(callee.as_str(), "init" | "init_repository" | "clone_from") {
            let is_git_lib = callee != "init"
                || prev_non_nl(tokens, prev)
                    .filter(|&dot| tokens[dot] == NsToken::Punct('.'))
                    .and_then(|dot| prev_non_nl(tokens, dot))
                    .is_some_and(|r| matches!(&tokens[r], NsToken::Ident(n) if n == "Repo"));
            if is_git_lib {
                let target_idx = usize::from(callee == "clone_from");
                let isolated = raw_args
                    .get(target_idx)
                    .is_some_and(|arg| is_safe_temp_path_expr(arg, temp_path_vars));
                calls.push(AnalyzedExecCall {
                    open: idx,
                    kind: ExecCallKind::Git {
                        targets_temp_dir: isolated,
                        is_isolated_repo_setup: isolated,
                    },
                    referenced_bindings: HashSet::new(),
                });
                continue;
            }
        }

        if !is_exec_sink_callee(callee) {
            continue;
        }

        // Analyze exec sink call: extract command, executable, cwd, and env binding refs.
        let mut referenced_bindings = HashSet::new();
        let mut has_temp_cwd = false;
        let mut cmd_arg: Option<&[NsToken]> = None;
        let mut executable_arg: Option<&[NsToken]> = None;
        let mut shell_enabled = matches!(callee.as_str(), "popen" | "exec" | "execSync" | "qx")
            || (callee == "system" && lang == NonShellLang::Python);

        if matches!(
            callee.as_str(),
            "run" | "Popen" | "call" | "check_call" | "check_output"
        ) {
            let mut has_pos_splat = false;
            let mut positional_idx = 0usize;
            for arg in &raw_args {
                if arg.len() >= 2 && arg[0] == NsToken::Punct('*') && arg[1] == NsToken::Punct('*')
                {
                    continue;
                }
                if arg.first() == Some(&NsToken::Punct('*')) {
                    has_pos_splat = true;
                    continue;
                }
                if arg.len() >= 3 && arg[1] == NsToken::Punct('=') {
                    if let NsToken::Ident(k) = &arg[0] {
                        let rhs = trim_newlines(&arg[2..]);
                        match k.as_str() {
                            "env" => {
                                referenced_bindings
                                    .extend(expand_binding_refs(rhs, binding_aliases));
                            }
                            "cwd" => {
                                has_temp_cwd = is_safe_temp_path_expr(rhs, temp_path_vars);
                            }
                            "shell" => {
                                shell_enabled = !is_falsy_shell_kwarg(rhs);
                            }
                            "args" => {
                                cmd_arg = Some(rhs);
                            }
                            "executable" => {
                                executable_arg = (!is_python_none_expr(rhs)).then_some(rhs);
                            }
                            _ => {}
                        }
                        continue;
                    }
                }
                if !has_pos_splat {
                    if positional_idx == 0 && cmd_arg.is_none() {
                        cmd_arg = Some(arg);
                    } else if positional_idx == 2
                        && executable_arg.is_none()
                        && !is_python_none_expr(arg)
                    {
                        executable_arg = Some(arg);
                    }
                    positional_idx += 1;
                }
            }
        } else if matches!(
            callee.as_str(),
            "spawn" | "spawnSync" | "execFile" | "execFileSync"
        ) {
            cmd_arg = raw_args.first().copied();
            for extra in raw_args.iter().skip(1) {
                if let Some(env_expr) = extract_js_object_field(extra, "env") {
                    referenced_bindings.extend(expand_binding_refs(env_expr, binding_aliases));
                }
                if let Some(cwd_expr) = extract_js_object_field(extra, "cwd") {
                    has_temp_cwd = is_safe_temp_path_expr(cwd_expr, temp_path_vars);
                }
                if js_options_has_shell(extra) {
                    shell_enabled = true;
                }
            }
        } else {
            cmd_arg = raw_args.first().copied();
        }

        let kind = if shell_enabled {
            // Shell-enabled calls are treated as opaque unless proven isolated.
            ExecCallKind::Opaque
        } else if let Some(cmd) = cmd_arg {
            if cmd.len() >= 2
                && matches!(cmd[0], NsToken::Punct('[' | '('))
                && matching_close(cmd, 0) == Some(cmd.len() - 1)
            {
                let mut elems: Vec<&[NsToken]> =
                    split_top_level(&cmd[1..cmd.len() - 1], &NsToken::Punct(','))
                        .into_iter()
                        .map(trim_newlines)
                        .filter(|e| !e.is_empty())
                        .collect();
                if let Some(exe) = executable_arg {
                    if elems.is_empty() {
                        elems.push(exe);
                    } else {
                        elems[0] = exe;
                    }
                }
                if elems.first().is_some_and(|e| expr_is_git_prog(e)) {
                    let (targets_temp_dir, is_isolated_repo_setup) =
                        analyze_git_argv_exprs(&elems, has_temp_cwd, temp_path_vars);
                    ExecCallKind::Git {
                        targets_temp_dir,
                        is_isolated_repo_setup,
                    }
                } else if elems.first().is_some_and(|e| expr_str_lit(e).is_some()) {
                    ExecCallKind::NonGitLiteral
                } else {
                    ExecCallKind::Opaque
                }
            } else if matches!(
                callee.as_str(),
                "spawn" | "spawnSync" | "execFile" | "execFileSync"
            ) && expr_is_git_prog(cmd)
            {
                let mut elems = vec![cmd];
                if let Some(second) = raw_args.get(1) {
                    if second.len() >= 2
                        && second[0] == NsToken::Punct('[')
                        && matching_close(second, 0) == Some(second.len() - 1)
                    {
                        elems.extend(
                            split_top_level(&second[1..second.len() - 1], &NsToken::Punct(','))
                                .into_iter()
                                .map(trim_newlines)
                                .filter(|e| !e.is_empty()),
                        );
                    }
                }
                let (targets_temp_dir, is_isolated_repo_setup) =
                    analyze_git_argv_exprs(&elems, has_temp_cwd, temp_path_vars);
                ExecCallKind::Git {
                    targets_temp_dir,
                    is_isolated_repo_setup,
                }
            } else {
                let effective_prog = executable_arg.unwrap_or(cmd);
                if expr_is_git_prog(effective_prog) {
                    ExecCallKind::Git {
                        targets_temp_dir: false,
                        is_isolated_repo_setup: false,
                    }
                } else if expr_str_lit(effective_prog).is_none() {
                    ExecCallKind::Opaque
                } else {
                    ExecCallKind::NonGitLiteral
                }
            }
        } else {
            ExecCallKind::NonGitLiteral
        };

        calls.push(AnalyzedExecCall {
            open: idx,
            kind,
            referenced_bindings,
        });
    }

    // Also catch `os.environ |= env`.
    for idx in 0..tokens.len() {
        if tokens[idx] == NsToken::PipeEq && is_process_env_receiver(tokens, idx) {
            let rhs = collect_expr_tokens(tokens, idx + 1);
            promoted_to_process_wide.extend(expand_binding_refs(&rhs, binding_aliases));
        }
    }

    (calls, promoted_to_process_wide)
}

/// The null device as a shell value, exactly: `/dev/null`, bare or in one
/// pair of quotes.
fn is_null_device_spelling(value: &str) -> bool {
    matches!(value, "/dev/null" | "'/dev/null'" | "\"/dev/null\"")
}

/// Whether every override names `GIT_CONFIG_GLOBAL` or `GIT_CONFIG_SYSTEM`
/// and sets it to the null device exactly, as a test sets them to keep the
/// user's and the machine's Git settings out of its run (false match of 28
/// December 2026). Every raw `VAR=value` word of those names is checked as
/// written, so a quoted variable or a substitution never reads as the null
/// device. Any other variable or value is not this case.
pub(super) fn is_null_device_shell_overrides(body: &str, overrides: &[(String, String)]) -> bool {
    let null_vars = |var: &str| matches!(var, "GIT_CONFIG_GLOBAL" | "GIT_CONFIG_SYSTEM");
    if overrides.is_empty()
        || !overrides
            .iter()
            .all(|(var, value)| null_vars(var) && is_null_device_spelling(value))
    {
        return false;
    }
    let expanded = expand_shell_commands(body);
    for segment in &expanded.segments {
        for word in split_raw_shell_words(segment) {
            if let Some((lhs, rhs)) = word.split_once('=') {
                if null_vars(lhs.trim_end_matches('+')) && !is_null_device_spelling(rhs) {
                    return false;
                }
            }
        }
    }
    true
}

/// [`is_null_device_shell_overrides`] for a non-shell script: each value is
/// the string `/dev/null` or `os.devnull`, nothing else.
pub(super) fn is_null_device_non_shell_overrides(overrides: &[EnvOverride]) -> bool {
    !overrides.is_empty()
        && overrides.iter().all(|ov| {
            matches!(ov.var.as_str(), "GIT_CONFIG_GLOBAL" | "GIT_CONFIG_SYSTEM")
                && match &ov.raw_shell_value {
                    Some(raw) => is_null_device_spelling(raw.trim_ascii()),
                    None => match unwrap_value_wrappers(&ov.value_tokens) {
                        [NsToken::Str {
                            value,
                            is_fstring: false,
                            is_backtick: false,
                        }] => value == "/dev/null",
                        [NsToken::Ident(module), NsToken::Punct('.'), NsToken::Ident(name)] => {
                            module == "os" && name == "devnull"
                        }
                        _ => false,
                    },
                }
        })
}

/// Whether all `GIT_CONFIG*` overrides in a non-shell script are isolated
/// `GIT_CONFIG_GLOBAL` overrides inside a genuine test file where every
/// override value has proven null/temp provenance and every override is bound
/// to isolated temporary-repository `git` operations.
pub(super) fn is_isolated_non_shell_test(
    path: &Path,
    lang: NonShellLang,
    tokens: &[NsToken],
    overrides: &[EnvOverride],
) -> bool {
    if overrides.is_empty()
        || !overrides
            .iter()
            .all(|ov| matches!(ov.var.as_str(), "GIT_CONFIG_GLOBAL" | "GIT_CONFIG_SYSTEM"))
        || !is_test_file_path(path)
        || !has_non_shell_test_structure(lang, tokens)
    {
        return false;
    }

    let (temp_path_vars, safe_value_vars) = collect_non_shell_temp_vars(tokens);
    if temp_path_vars.is_empty() {
        return false;
    }

    // 1. Every override value must be provably null or inside a test-created temp dir.
    let values_safe = overrides.iter().all(|ov| {
        if let Some(raw) = &ov.raw_shell_value {
            is_safe_shell_config_value(raw, &temp_path_vars)
        } else {
            is_safe_null_or_temp_expr(&ov.value_tokens, &temp_path_vars, &safe_value_vars)
        }
    });
    if !values_safe {
        return false;
    }

    // 2. Bind repository setup, temp directory, and every override to isolated git operations.
    let binding_aliases = collect_env_binding_aliases(tokens);
    let (exec_calls, promoted_to_process_wide) =
        collect_non_shell_exec_calls(tokens, lang, &temp_path_vars, &binding_aliases);

    // Must actually create/init/clone a repository inside a proven temp directory.
    if !exec_calls.iter().any(AnalyzedExecCall::is_isolated_setup) {
        return false;
    }

    let mut has_process_wide = false;
    for ov in overrides {
        match &ov.origin {
            OverrideOrigin::Unbound => return false,
            OverrideOrigin::ProcessWide => {
                has_process_wide = true;
            }
            OverrideOrigin::LocalBinding(name) | OverrideOrigin::HelperReturn(name) => {
                if promoted_to_process_wide.contains(name) {
                    has_process_wide = true;
                    continue;
                }
                let consumers: Vec<&AnalyzedExecCall> = exec_calls
                    .iter()
                    .filter(|c| c.referenced_bindings.contains(name))
                    .collect();
                if consumers.is_empty() || !consumers.iter().all(|c| c.is_isolated_git()) {
                    return false;
                }
            }
            OverrideOrigin::ExecCall(call_open) => {
                let Some(call) = exec_calls.iter().find(|c| c.open == *call_open) else {
                    return false;
                };
                if !call.is_isolated_git() {
                    return false;
                }
            }
        }
    }

    if has_process_wide {
        let all_isolated = exec_calls
            .iter()
            .filter(|c| c.is_git_or_opaque())
            .all(AnalyzedExecCall::is_isolated_git);
        if !all_isolated {
            return false;
        }
    }

    true
}

fn has_shell_test_structure(body: &str) -> bool {
    for raw_line in body.split('\n') {
        let line = raw_line.trim_ascii();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with("@test ") || line.starts_with("assert_") {
            return true;
        }
        if let Some(rest) = line.strip_prefix("function ") {
            let rest = rest.trim_ascii_start();
            if rest.starts_with("test_") || rest.starts_with("test-") {
                return true;
            }
        }
        if (line.starts_with("test_") || line.starts_with("test-")) && line.contains("()") {
            return true;
        }
    }
    false
}

/// Split a shell segment into quote-preserving raw words (respecting `'...'`,
/// `"..."`, `$(...)`, `` `...` ``, and backslash escapes) so single-quoted
/// literals like `'$tmp/cfg'` are never confused with expanded `"$tmp/cfg"`.
fn split_raw_shell_words(segment: &str) -> Vec<String> {
    let bytes = segment.as_bytes();
    let mut words = Vec::new();
    let mut at = 0usize;

    while at < bytes.len() {
        while at < bytes.len() && bytes[at].is_ascii_whitespace() {
            at += 1;
        }
        if at >= bytes.len() || bytes[at] == b'#' {
            break;
        }
        let start = at;
        let mut in_single = false;
        let mut in_double = false;
        let mut subst_depth = 0usize;
        let mut in_backtick = false;
        while at < bytes.len() {
            let b = bytes[at];
            if in_single {
                if b == b'\'' {
                    in_single = false;
                }
                at += 1;
                continue;
            }
            if b == b'\\' && at + 1 < bytes.len() {
                at += 2;
                continue;
            }
            if in_backtick {
                if b == b'`' {
                    in_backtick = false;
                }
                at += 1;
                continue;
            }
            if in_double {
                if b == b'"' && subst_depth == 0 {
                    in_double = false;
                } else if b == b'$' && bytes.get(at + 1) == Some(&b'(') {
                    subst_depth += 1;
                    at += 2;
                    continue;
                } else if b == b')' && subst_depth > 0 {
                    subst_depth -= 1;
                } else if b == b'`' {
                    in_backtick = true;
                }
                at += 1;
                continue;
            }
            if subst_depth > 0 {
                if b == b'\'' {
                    in_single = true;
                } else if b == b'"' {
                    in_double = true;
                } else if b == b'$' && bytes.get(at + 1) == Some(&b'(') {
                    subst_depth += 1;
                    at += 2;
                    continue;
                } else if b == b')' {
                    subst_depth -= 1;
                }
                at += 1;
                continue;
            }
            match b {
                b'\'' => in_single = true,
                b'"' => in_double = true,
                b'`' => in_backtick = true,
                b'$' if bytes.get(at + 1) == Some(&b'(') => {
                    subst_depth += 1;
                    at += 2;
                    continue;
                }
                c if c.is_ascii_whitespace() => break,
                _ => {}
            }
            at += 1;
        }
        words.push(segment[start..at].to_string());
    }
    words
}

fn strip_matching_double_quotes(s: &str) -> &str {
    s.strip_prefix('"')
        .and_then(|r| r.strip_suffix('"'))
        .unwrap_or(s)
}

/// Whether `rhs` is strictly a standalone `mktemp` command substitution
/// creating a temporary directory/file under the system temp directory (no
/// surrounding path text, no `-p`/`--tmpdir=<dir>`, no CWD positional template).
fn is_strict_shell_mktemp(rhs: &str) -> bool {
    let trimmed = strip_matching_double_quotes(rhs.trim_ascii());
    let inner = if let Some(rest) = trimmed.strip_prefix("$(").and_then(|r| r.strip_suffix(')')) {
        rest
    } else if let Some(rest) = trimmed.strip_prefix('`').and_then(|r| r.strip_suffix('`')) {
        rest
    } else {
        return false;
    };
    if inner.contains([';', '&', '|', '\n', '\r', '`']) || inner.contains("$(") {
        return false;
    }
    let words = command_argv(inner);
    let Some(first) = words.first() else {
        return false;
    };
    if basename(first) != "mktemp" {
        return false;
    }
    let mut at = 1usize;
    while at < words.len() {
        let arg = words[at].as_str();
        if matches!(
            arg,
            "-d" | "--directory" | "-q" | "--quiet" | "-u" | "--dry-run" | "--tmpdir"
        ) {
            at += 1;
            continue;
        }
        if arg == "-t" {
            let Some(prefix) = words.get(at + 1) else {
                return false;
            };
            if !is_safe_single_component_name(prefix) {
                return false;
            }
            at += 2;
            continue;
        }
        if let Some(short) = arg.strip_prefix('-') {
            if !short.is_empty()
                && !short.starts_with('-')
                && short.chars().all(|c| matches!(c, 'd' | 'q' | 'u'))
            {
                at += 1;
                continue;
            }
        }
        // Reject `-p`, `--tmpdir=<dir>`, and positional templates (which create in CWD).
        return false;
    }
    true
}

/// Whether `raw` is strictly a shell variable expansion referencing a proven
/// `temp_vars` entry (optionally with a safe relative suffix and NO single
/// quotes that would suppress expansion).
fn is_safe_shell_temp_path(raw: &str, temp_vars: &HashSet<String>) -> bool {
    let trimmed = raw.trim_ascii();
    if trimmed.starts_with('\'') || trimmed.ends_with('\'') {
        return false;
    }
    let val = strip_matching_double_quotes(trimmed);
    if val.contains(['"', '\'', '`', '\n', '\r']) || val.contains("$(") {
        return false;
    }
    if let Some(rest) = val.strip_prefix("${") {
        let Some((var, after)) = rest.split_once('}') else {
            return false;
        };
        if !temp_vars.contains(var) {
            return false;
        }
        if after.is_empty() {
            return true;
        }
        return after
            .strip_prefix('/')
            .is_some_and(is_safe_relative_path_segment);
    }
    if let Some(rest) = val.strip_prefix('$') {
        let var_len = rest
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
            .count();
        if var_len == 0 {
            return false;
        }
        let var = &rest[..var_len];
        let after = &rest[var_len..];
        if !temp_vars.contains(var) {
            return false;
        }
        if after.is_empty() {
            return true;
        }
        return after
            .strip_prefix('/')
            .is_some_and(is_safe_relative_path_segment);
    }
    false
}

fn is_safe_shell_config_value(raw: &str, temp_vars: &HashSet<String>) -> bool {
    let trimmed = raw.trim_ascii();
    let unquoted = trimmed
        .strip_prefix('"')
        .and_then(|r| r.strip_suffix('"'))
        .or_else(|| {
            trimmed
                .strip_prefix('\'')
                .and_then(|r| r.strip_suffix('\''))
        })
        .unwrap_or(trimmed);
    if is_null_literal(unquoted) {
        return true;
    }
    is_safe_shell_temp_path(trimmed, temp_vars)
}

#[derive(Debug, Clone)]
enum ShellVarWrite {
    Assign(String),
    Opaque,
}

fn is_valid_shell_var_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .as_bytes()
            .first()
            .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Split a shell script body into top-level logical statements on unquoted
/// statement separators (`\n`, `;`, `&`, `|`, `{`, `}`) while keeping
/// command substitutions (`$(...)` and `` `...` ``) intact, and also extract
/// any inner command-substitution bodies so assignments nested inside `$(...)`
/// still participate in variable poisoning.
#[allow(clippy::too_many_lines)]
fn split_shell_statements(body: &str) -> Vec<String> {
    let bytes = body.as_bytes();
    let mut out = Vec::new();
    let mut at = 0usize;
    let mut seg_start = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut subst_depth = 0usize;
    let mut in_backtick = false;
    let mut subst_starts: Vec<usize> = Vec::new();
    let mut backtick_start: Option<usize> = None;

    while at < bytes.len() {
        let b = bytes[at];
        if in_single {
            if b == b'\'' {
                in_single = false;
            }
            at += 1;
            continue;
        }
        if b == b'\\' && at + 1 < bytes.len() {
            at += 2;
            continue;
        }
        if in_backtick {
            if b == b'`' {
                in_backtick = false;
                if let Some(s) = backtick_start.take() {
                    out.extend(split_shell_statements(&body[s..at]));
                }
            }
            at += 1;
            continue;
        }
        if in_double {
            if b == b'"' && subst_depth == 0 {
                in_double = false;
            } else if b == b'$' && bytes.get(at + 1) == Some(&b'(') {
                subst_depth += 1;
                if subst_depth == 1 {
                    subst_starts.push(at + 2);
                }
                at += 2;
                continue;
            } else if b == b')' && subst_depth > 0 {
                subst_depth -= 1;
                if subst_depth == 0 {
                    if let Some(s) = subst_starts.pop() {
                        out.extend(split_shell_statements(&body[s..at]));
                    }
                }
            } else if b == b'`' {
                in_backtick = true;
                backtick_start = Some(at + 1);
            }
            at += 1;
            continue;
        }
        if subst_depth > 0 {
            if b == b'\'' {
                in_single = true;
            } else if b == b'"' {
                in_double = true;
            } else if b == b'$' && bytes.get(at + 1) == Some(&b'(') {
                subst_depth += 1;
                at += 2;
                continue;
            } else if b == b')' {
                subst_depth -= 1;
                if subst_depth == 0 {
                    if let Some(s) = subst_starts.pop() {
                        out.extend(split_shell_statements(&body[s..at]));
                    }
                }
            }
            at += 1;
            continue;
        }
        match b {
            b'#' if at == seg_start
                || bytes
                    .get(at.saturating_sub(1))
                    .is_some_and(u8::is_ascii_whitespace) =>
            {
                let piece = body[seg_start..at].trim_ascii();
                if !piece.is_empty() {
                    out.push(piece.to_string());
                }
                while at < bytes.len() && bytes[at] != b'\n' {
                    at += 1;
                }
                seg_start = at;
            }
            b'\'' => {
                in_single = true;
                at += 1;
            }
            b'"' => {
                in_double = true;
                at += 1;
            }
            b'`' => {
                in_backtick = true;
                backtick_start = Some(at + 1);
                at += 1;
            }
            b'$' if bytes.get(at + 1) == Some(&b'(') => {
                subst_depth += 1;
                subst_starts.push(at + 2);
                at += 2;
            }
            b'\n' | b';' | b'&' | b'|' => {
                let piece = body[seg_start..at].trim_ascii();
                if !piece.is_empty() {
                    out.push(piece.to_string());
                }
                at += 1;
                seg_start = at;
            }
            b'{' | b'}'
                if (at == seg_start
                    || bytes
                        .get(at.saturating_sub(1))
                        .is_some_and(u8::is_ascii_whitespace))
                    && bytes
                        .get(at + 1)
                        .is_none_or(|c| c.is_ascii_whitespace() || *c == b';') =>
            {
                let piece = body[seg_start..at].trim_ascii();
                if !piece.is_empty() {
                    out.push(piece.to_string());
                }
                at += 1;
                seg_start = at;
            }
            _ => {
                at += 1;
            }
        }
    }
    let tail = body[seg_start..].trim_ascii();
    if !tail.is_empty() {
        out.push(tail.to_string());
    }
    out
}

/// Collect shell variables with proven temporary-directory provenance via a
/// monotone fixed-point across all statements in `body`: ANY unsafe assignment,
/// `unset`, `read`, `for`, or `+=` anywhere in the script prevents the
/// variable (and anything derived from it) from entering `temp_vars`.
#[allow(clippy::too_many_lines)]
fn collect_shell_temp_vars(body: &str) -> HashSet<String> {
    let statements = split_shell_statements(body);
    let mut writes: HashMap<String, Vec<ShellVarWrite>> = HashMap::new();

    for segment in &statements {
        let mut words = split_raw_shell_words(segment);
        strip_reserved_words(&mut words);
        if words.is_empty() {
            continue;
        }
        let first = words[0].as_str();
        if first == "for" {
            if let Some(var) = words.get(1).filter(|v| is_valid_shell_var_name(v)) {
                writes
                    .entry(var.clone())
                    .or_default()
                    .push(ShellVarWrite::Opaque);
            }
            continue;
        }
        if first == "unset" {
            for w in &words[1..] {
                if is_valid_shell_var_name(w) {
                    writes
                        .entry(w.clone())
                        .or_default()
                        .push(ShellVarWrite::Opaque);
                }
            }
            continue;
        }
        if first == "read" {
            for w in &words[1..] {
                if !w.starts_with('-') && is_valid_shell_var_name(w) {
                    writes
                        .entry(w.clone())
                        .or_default()
                        .push(ShellVarWrite::Opaque);
                }
            }
            continue;
        }

        let start = if matches!(
            first,
            "local" | "readonly" | "export" | "declare" | "typeset"
        ) {
            let mut idx = 1;
            while idx < words.len() && words[idx].starts_with('-') {
                idx += 1;
            }
            idx
        } else {
            0
        };

        for w in &words[start..] {
            let Some((raw_lhs, rhs)) = w.split_once('=') else {
                if start == 0 {
                    // Stop at the command word once leading assignments finish.
                    break;
                }
                continue;
            };
            if let Some(base_var) = raw_lhs.strip_suffix('+') {
                if is_valid_shell_var_name(base_var) {
                    writes
                        .entry(base_var.to_string())
                        .or_default()
                        .push(ShellVarWrite::Opaque);
                }
                continue;
            }
            if let Some((base_var, _)) = raw_lhs.split_once('[') {
                if is_valid_shell_var_name(base_var) {
                    writes
                        .entry(base_var.to_string())
                        .or_default()
                        .push(ShellVarWrite::Opaque);
                }
                continue;
            }
            if is_valid_shell_var_name(raw_lhs) {
                writes
                    .entry(raw_lhs.to_string())
                    .or_default()
                    .push(ShellVarWrite::Assign(rhs.to_string()));
            }
        }
    }

    let mut temp_vars = HashSet::new();
    for _ in 0..6 {
        let mut changed = false;
        for (var, var_writes) in &writes {
            if var_writes.is_empty() || temp_vars.contains(var) {
                continue;
            }
            let all_safe = var_writes.iter().all(|w| match w {
                ShellVarWrite::Assign(rhs) => {
                    is_strict_shell_mktemp(rhs) || is_safe_shell_temp_path(rhs, &temp_vars)
                }
                ShellVarWrite::Opaque => false,
            });
            if all_safe {
                temp_vars.insert(var.clone());
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    temp_vars
}

/// Inspect a raw-word slice for a `git` command (`args` starting after `git`).
/// Returns `(targets_temp_dir, is_isolated_repo_setup)`.
#[allow(clippy::too_many_lines)]
fn analyze_shell_git_args(args: &[String], temp_vars: &HashSet<String>) -> (bool, bool) {
    let mut cwd_temp = false;
    let mut explicit_git_dir_temp = false;
    let mut explicit_work_tree_temp = false;
    let mut is_bare = false;
    let mut idx = 0usize;

    while idx < args.len() {
        let arg = args[idx].as_str();
        if arg == "-C" {
            let Some(dir) = args.get(idx + 1) else {
                return (false, false);
            };
            if is_safe_shell_temp_path(dir, temp_vars) {
                cwd_temp = true;
            } else if cwd_temp && is_safe_shell_relative_segment(dir) {
                // Relative `-C` inside an already-proven temp dir stays inside it.
            } else {
                return (false, false);
            }
            idx += 2;
            continue;
        }
        if arg == "--git-dir" {
            let Some(dir) = args.get(idx + 1) else {
                return (false, false);
            };
            if !is_shell_temp_or_cwd_segment(dir, cwd_temp, temp_vars) {
                return (false, false);
            }
            explicit_git_dir_temp = true;
            idx += 2;
            continue;
        }
        if let Some(dir) = arg.strip_prefix("--git-dir=") {
            if !is_shell_temp_or_cwd_segment(dir, cwd_temp, temp_vars) {
                return (false, false);
            }
            explicit_git_dir_temp = true;
            idx += 1;
            continue;
        }
        if arg == "--work-tree" {
            let Some(dir) = args.get(idx + 1) else {
                return (false, false);
            };
            if !is_shell_temp_or_cwd_segment(dir, cwd_temp, temp_vars) {
                return (false, false);
            }
            explicit_work_tree_temp = true;
            idx += 2;
            continue;
        }
        if let Some(dir) = arg.strip_prefix("--work-tree=") {
            if !is_shell_temp_or_cwd_segment(dir, cwd_temp, temp_vars) {
                return (false, false);
            }
            explicit_work_tree_temp = true;
            idx += 1;
            continue;
        }
        if arg.starts_with("-C") && arg.len() > 2 {
            return (false, false);
        }
        if arg == "--bare" {
            is_bare = true;
            idx += 1;
            continue;
        }
        if arg == "-c" {
            let Some(val) = args.get(idx + 1) else {
                return (false, false);
            };
            let unquoted = strip_matching_double_quotes(val.trim_ascii());
            if is_git_core_worktree_config(unquoted) {
                return (false, false);
            }
            idx += 2;
            continue;
        }
        if matches!(
            arg,
            "--namespace" | "--config-env" | "--super-prefix" | "--attr-source"
        ) {
            if idx + 1 >= args.len() {
                return (false, false);
            }
            idx += 2;
            continue;
        }
        if arg.starts_with('-') {
            if !is_known_git_global_flag(arg) {
                return (false, false);
            }
            idx += 1;
            continue;
        }
        break;
    }

    let Some(subcmd) = args.get(idx).map(String::as_str) else {
        return (false, false);
    };
    if subcmd.is_empty()
        || !subcmd
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return (false, false);
    }

    if subcmd == "init" {
        let mut at = idx + 1;
        let mut after_double_dash = false;
        let mut init_bare = is_bare;
        let mut separate_git_dir_temp = false;
        let mut dir_operand: Option<&str> = None;
        while at < args.len() {
            let arg = args[at].as_str();
            if !after_double_dash {
                if arg == "--" {
                    after_double_dash = true;
                    at += 1;
                    continue;
                }
                if arg == "--bare" {
                    init_bare = true;
                    at += 1;
                    continue;
                }
                if arg == "--separate-git-dir" {
                    let Some(dir) = args.get(at + 1) else {
                        return (false, false);
                    };
                    if !is_shell_temp_or_cwd_segment(dir, cwd_temp, temp_vars) {
                        return (false, false);
                    }
                    separate_git_dir_temp = true;
                    at += 2;
                    continue;
                }
                if let Some(dir) = arg.strip_prefix("--separate-git-dir=") {
                    if !is_shell_temp_or_cwd_segment(dir, cwd_temp, temp_vars) {
                        return (false, false);
                    }
                    separate_git_dir_temp = true;
                    at += 1;
                    continue;
                }
                if matches!(
                    arg,
                    "-b" | "--initial-branch" | "--template" | "--object-format" | "--ref-format"
                ) {
                    if at + 1 >= args.len() {
                        return (false, false);
                    }
                    at += 2;
                    continue;
                }
                if arg.starts_with('-') {
                    if !is_known_git_init_flag(arg) {
                        return (false, false);
                    }
                    at += 1;
                    continue;
                }
            }
            if dir_operand.is_some() {
                return (false, false);
            }
            dir_operand = Some(arg);
            at += 1;
        }
        let dest_temp = if let Some(dir) = dir_operand {
            if !is_shell_temp_or_cwd_segment(dir, cwd_temp, temp_vars) {
                return (false, false);
            }
            true
        } else {
            cwd_temp
        };
        let isolated = if separate_git_dir_temp {
            dest_temp
        } else if init_bare {
            explicit_git_dir_temp || dest_temp
        } else {
            dest_temp || (explicit_git_dir_temp && explicit_work_tree_temp)
        };
        return (isolated, isolated);
    }

    if subcmd == "clone" {
        let mut at = idx + 1;
        let mut after_double_dash = false;
        let mut clone_bare = is_bare;
        let mut separate_git_dir_temp = false;
        let mut positionals: Vec<&str> = Vec::new();
        while at < args.len() {
            let arg = args[at].as_str();
            if !after_double_dash {
                if arg == "--" {
                    after_double_dash = true;
                    at += 1;
                    continue;
                }
                if matches!(arg, "--bare" | "--mirror") {
                    clone_bare = true;
                    at += 1;
                    continue;
                }
                if arg == "--separate-git-dir" {
                    let Some(dir) = args.get(at + 1) else {
                        return (false, false);
                    };
                    if !is_shell_temp_or_cwd_segment(dir, cwd_temp, temp_vars) {
                        return (false, false);
                    }
                    separate_git_dir_temp = true;
                    at += 2;
                    continue;
                }
                if let Some(dir) = arg.strip_prefix("--separate-git-dir=") {
                    if !is_shell_temp_or_cwd_segment(dir, cwd_temp, temp_vars) {
                        return (false, false);
                    }
                    separate_git_dir_temp = true;
                    at += 1;
                    continue;
                }
                if matches!(arg, "-c" | "--config") {
                    let Some(val) = args.get(at + 1) else {
                        return (false, false);
                    };
                    let unquoted = strip_matching_double_quotes(val.trim_ascii());
                    if is_git_core_worktree_config(unquoted) {
                        return (false, false);
                    }
                    at += 2;
                    continue;
                }
                if matches!(
                    arg,
                    "-b" | "--branch"
                        | "-o"
                        | "--origin"
                        | "--depth"
                        | "--shallow-since"
                        | "--shallow-exclude"
                        | "--reference"
                        | "--reference-if-able"
                        | "--template"
                        | "-u"
                        | "--upload-pack"
                        | "--filter"
                        | "--bundle-uri"
                        | "-j"
                        | "--jobs"
                        | "--server-option"
                        | "--revision"
                ) {
                    if at + 1 >= args.len() {
                        return (false, false);
                    }
                    at += 2;
                    continue;
                }
                if arg.starts_with('-') {
                    if !is_known_git_clone_flag(arg) {
                        return (false, false);
                    }
                    at += 1;
                    continue;
                }
                if (arg.contains(['$', '`']) || arg.starts_with(['"', '\'']))
                    && !is_safe_shell_temp_path(arg, temp_vars)
                {
                    let unquoted = arg
                        .strip_prefix('"')
                        .and_then(|r| r.strip_suffix('"'))
                        .or_else(|| arg.strip_prefix('\'').and_then(|r| r.strip_suffix('\'')))
                        .unwrap_or(arg);
                    if unquoted.starts_with('-') || arg.contains(['$', '`']) {
                        return (false, false);
                    }
                }
            }
            positionals.push(arg);
            at += 1;
        }
        if positionals.is_empty() || positionals.len() > 2 {
            return (false, false);
        }
        let dest_temp = if let Some(dest) = positionals.get(1) {
            if !is_shell_temp_or_cwd_segment(dest, cwd_temp, temp_vars) {
                return (false, false);
            }
            true
        } else {
            cwd_temp
        };
        let git_dir_temp = separate_git_dir_temp || explicit_git_dir_temp || dest_temp;
        let work_tree_temp = clone_bare || explicit_work_tree_temp || dest_temp;
        let isolated = dest_temp && git_dir_temp && work_tree_temp;
        return (isolated, isolated);
    }

    let effective_git_dir_temp = explicit_git_dir_temp || cwd_temp;
    let effective_work_tree_temp = is_bare || explicit_work_tree_temp || cwd_temp;
    (effective_git_dir_temp && effective_work_tree_temp, false)
}

/// Whether all `GIT_CONFIG*` overrides in a shell script are isolated
/// `GIT_CONFIG_GLOBAL` overrides inside a genuine test script where every
/// temporary path has strict `mktemp` provenance and every override is bound
/// to isolated temporary-repository `git` operations.
pub(super) fn is_isolated_shell_test(
    path: &Path,
    body: &str,
    overrides: &[(String, String)],
) -> bool {
    if overrides.is_empty()
        || !overrides
            .iter()
            .all(|(var, _)| matches!(var.as_str(), "GIT_CONFIG_GLOBAL" | "GIT_CONFIG_SYSTEM"))
        || !is_test_file_path(path)
        || !has_shell_test_structure(body)
    {
        return false;
    }

    let expanded = expand_shell_commands(body);
    let temp_vars = collect_shell_temp_vars(body);
    if temp_vars.is_empty() {
        return false;
    }

    // Verify every raw `GIT_CONFIG_GLOBAL=...` assignment in the segments
    // (preserving quotes so single-quoted `'$tmp/cfg'` cannot pass).
    let mut saw_isolated_setup = false;
    let mut has_shell_wide_override = false;
    let mut has_unbound_git = false;

    for segment in &expanded.segments {
        let mut tokens = shell_tokens(segment);
        strip_reserved_words(&mut tokens);
        if tokens.is_empty() {
            continue;
        }
        let seg_overrides = git_config_envs_in_segment(segment, &tokens);
        let mut raw_words = split_raw_shell_words(segment);
        strip_reserved_words(&mut raw_words);

        if !seg_overrides.is_empty() {
            // Check raw quote-preserving values for every GIT_CONFIG_GLOBAL assignment on this segment.
            let mut checked_any_raw = false;
            for w in &raw_words {
                if let Some((lhs, rhs)) = w.split_once('=') {
                    let var = lhs.trim_end_matches('+');
                    if matches!(var, "GIT_CONFIG_GLOBAL" | "GIT_CONFIG_SYSTEM") {
                        if !is_safe_shell_config_value(rhs, &temp_vars) {
                            return false;
                        }
                        checked_any_raw = true;
                    }
                }
            }
            if !checked_any_raw
                && !seg_overrides
                    .iter()
                    .all(|(_, val)| is_safe_shell_config_value(val, &temp_vars))
            {
                return false;
            }
        }

        let Some((prog, args)) = strip_launchers(&raw_words) else {
            if !seg_overrides.is_empty() {
                has_shell_wide_override = true;
            }
            continue;
        };
        let prog_base = basename(prog);
        if prog_base == "eval" {
            return false;
        }
        if matches!(
            prog_base,
            "export" | "declare" | "typeset" | "local" | "readonly"
        ) {
            if !seg_overrides.is_empty() {
                has_shell_wide_override = true;
            }
            continue;
        }

        let is_git = prog_base == "git";
        let (targets_temp, is_setup) = if is_git {
            analyze_shell_git_args(args, &temp_vars)
        } else {
            (false, false)
        };

        if is_setup {
            saw_isolated_setup = true;
        }
        if is_git && !targets_temp {
            has_unbound_git = true;
        }
        if !seg_overrides.is_empty() && (!is_git || !targets_temp) {
            return false;
        }
    }

    saw_isolated_setup && (!has_shell_wide_override || !has_unbound_git)
}
