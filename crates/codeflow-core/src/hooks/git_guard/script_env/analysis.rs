//! Script-content analysis for `git.policy_authority` (`script_env`):
//!
//! 1. **Literal-string-in-data discrimination (item 2457):** tokenize non-shell
//!    scripts (Python, Perl, Ruby, JavaScript) and detect actual environment
//!    variable writes/exports or process/shell execution sinks rather than
//!    flagging mere string-literal, comment, or denylist mentions.
//! 2. **Isolated-test `GIT_CONFIG_GLOBAL` validation (item 2457):** allow
//!    `GIT_CONFIG_GLOBAL` overrides (alongside `GIT_CONFIG_NOSYSTEM`) ONLY
//!    inside genuine test files acting on an isolated temporary repository
//!    whose override values point exclusively to null (`os.devnull`,
//!    `/dev/null`, `NUL`, empty) or paths derived directly from a test-created
//!    temporary directory with no parent traversal.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use super::{
    expand_shell_commands, git_config_envs_in_segment, is_git_config_var, shell_tokens,
    strip_reserved_words,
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
    Newline,
}

#[derive(Debug, Clone)]
pub(super) struct EnvOverride {
    pub(super) var: String,
    pub(super) value_tokens: Vec<NsToken>,
    pub(super) raw_shell_value: Option<String>,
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
            | b'@' | b'/' | b'+' | b'*' => {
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
                    // Explicit `Str + Str`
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
                    // Python adjacent string literals `"GIT_CONFIG_" "GLOBAL"`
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

/// Extract all `GIT_CONFIG*` environment variable writes/exports performed by
/// a non-shell script. Mere mentions inside comments, docstrings, assertions,
/// denylists, reads, or deletes are ignored.
pub(super) fn extract_non_shell_overrides(
    tokens: &[NsToken],
    lang: NonShellLang,
) -> Vec<EnvOverride> {
    let (key_aliases, shell_cmd_aliases) = collect_string_aliases(tokens);
    let mut overrides = Vec::new();
    let mut stack: Vec<char> = Vec::new();

    for idx in 0..tokens.len() {
        match &tokens[idx] {
            NsToken::Punct('(') => {
                collect_call_overrides(
                    tokens,
                    idx,
                    &key_aliases,
                    &shell_cmd_aliases,
                    &mut overrides,
                );
                stack.push('(');
            }
            NsToken::Punct('[') => {
                collect_subscript_override(tokens, idx, &key_aliases, &mut overrides);
                stack.push('[');
            }
            NsToken::Punct('{') => {
                collect_perl_env_brace_override(tokens, idx, &key_aliases, &mut overrides);
                stack.push('{');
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
                    });
                }
            }
            _ => {
                collect_kv_or_kwarg_override(tokens, idx, &stack, &key_aliases, &mut overrides);
            }
        }
    }

    overrides
}

type KeyAliases = HashMap<String, String>;
type ShellCmdAliases = HashMap<String, Vec<(String, String)>>;

fn collect_string_aliases(tokens: &[NsToken]) -> (KeyAliases, ShellCmdAliases) {
    let mut key_aliases = HashMap::new();
    let mut shell_cmd_aliases = HashMap::new();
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
        if let NsToken::Str {
            value,
            is_fstring: false,
            is_backtick: false,
        } = &tokens[rhs]
        {
            let standalone = tokens.get(rhs + 1).is_none_or(|t| {
                matches!(
                    t,
                    NsToken::Newline | NsToken::Punct(';' | ',' | ')' | ']' | '}')
                )
            });
            if standalone {
                if is_git_config_var(value) {
                    key_aliases.insert(name.clone(), value.clone());
                } else {
                    let shell_ovs = shell_text_git_config_overrides(value);
                    if !shell_ovs.is_empty() {
                        shell_cmd_aliases.insert(name.clone(), shell_ovs);
                    }
                }
            }
        }
    }
    (key_aliases, shell_cmd_aliases)
}

fn collect_call_overrides(
    tokens: &[NsToken],
    open: usize,
    key_aliases: &HashMap<String, String>,
    shell_cmd_aliases: &HashMap<String, Vec<(String, String)>>,
    overrides: &mut Vec<EnvOverride>,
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
        collect_setter_call_override(inner, key_aliases, overrides);
    } else if matches!(callee.as_str(), "update" | "dict") {
        collect_pair_sequence_overrides(inner, key_aliases, overrides);
    }
    if is_exec_sink_callee(callee) {
        collect_exec_sink_overrides(inner, shell_cmd_aliases, overrides);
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
                overrides.push(EnvOverride {
                    var,
                    value_tokens: collect_expr_tokens(tokens, eq + 1),
                    raw_shell_value: None,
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
            overrides.push(EnvOverride {
                var: name.clone(),
                value_tokens: collect_expr_tokens(tokens, eq + 1),
                raw_shell_value: None,
            });
        }
    }
}

fn collect_kv_or_kwarg_override(
    tokens: &[NsToken],
    idx: usize,
    stack: &[char],
    key_aliases: &HashMap<String, String>,
    overrides: &mut Vec<EnvOverride>,
) {
    // Dict / object literal entry inside `{ ... }`: `<key> : <val>`
    let in_braces = stack.last() == Some(&'{');
    let prev_is_entry_start = prev_non_nl(tokens, idx)
        .is_some_and(|p| matches!(tokens[p], NsToken::Punct('{' | ',' | ';')));
    if in_braces && prev_is_entry_start {
        if let Some(colon) = next_non_nl(tokens, idx + 1) {
            if tokens[colon] == NsToken::Punct(':') {
                if let Some(var) = resolve_git_config_key(&tokens[idx], key_aliases, true) {
                    overrides.push(EnvOverride {
                        var,
                        value_tokens: collect_expr_tokens(tokens, colon + 1),
                        raw_shell_value: None,
                    });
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
                    overrides.push(EnvOverride {
                        var,
                        value_tokens: collect_expr_tokens(tokens, arrow + 1),
                        raw_shell_value: None,
                    });
                }
            }
        }
    }

    // Keyword argument inside `(...)`: `GIT_CONFIG_* = <val>`
    let in_parens = stack.last() == Some(&'(');
    let prev_is_arg_start =
        prev_non_nl(tokens, idx).is_some_and(|p| matches!(tokens[p], NsToken::Punct('(' | ',')));
    if in_parens && prev_is_arg_start {
        if let NsToken::Ident(name) = &tokens[idx] {
            if is_git_config_var(name) {
                if let Some(eq) = next_non_nl(tokens, idx + 1) {
                    if tokens[eq] == NsToken::Punct('=') {
                        overrides.push(EnvOverride {
                            var: name.clone(),
                            value_tokens: collect_expr_tokens(tokens, eq + 1),
                            raw_shell_value: None,
                        });
                    }
                }
            }
        }
    }
}

fn collect_setter_call_override(
    inner: &[NsToken],
    key_aliases: &HashMap<String, String>,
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
        });
    }
}

fn collect_pair_sequence_overrides(
    inner: &[NsToken],
    key_aliases: &HashMap<String, String>,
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
        collect_setter_call_override(pair, key_aliases, overrides);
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

fn collect_exec_sink_overrides(
    inner: &[NsToken],
    shell_cmd_aliases: &HashMap<String, Vec<(String, String)>>,
    overrides: &mut Vec<EnvOverride>,
) {
    let mut depth = 0usize;
    let mut at = 0usize;
    while at < inner.len() {
        match &inner[at] {
            NsToken::Punct('(' | '[' | '{') => {
                depth += 1;
            }
            NsToken::Punct(')' | ']' | '}') => {
                depth = depth.saturating_sub(1);
            }
            NsToken::Str { value, .. } if depth <= 1 => {
                // Direct shell command string or argv element `GIT_CONFIG*=...`.
                let found = shell_text_git_config_overrides(value);
                for (var, raw_val) in found {
                    overrides.push(EnvOverride {
                        var,
                        value_tokens: Vec::new(),
                        raw_shell_value: Some(raw_val),
                    });
                }
            }
            NsToken::Ident(name) if depth == 0 => {
                if let Some(found) = shell_cmd_aliases.get(name) {
                    for (var, raw_val) in found {
                        overrides.push(EnvOverride {
                            var: var.clone(),
                            value_tokens: Vec::new(),
                            raw_shell_value: Some(raw_val.clone()),
                        });
                    }
                }
            }
            _ => {}
        }
        at += 1;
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

fn acts_on_isolated_temp_repo_non_shell(tokens: &[NsToken]) -> bool {
    let has_temp_dir = tokens.iter().any(|t| {
        matches!(
            t,
            NsToken::Ident(n)
                if matches!(
                    n.as_str(),
                    "TemporaryDirectory"
                        | "mkdtemp"
                        | "tmp_path"
                        | "tmpdir"
                        | "tmp_path_factory"
                        | "mkdtempSync"
                        | "mktmpdir"
                        | "tempdir"
                )
        )
    });
    if !has_temp_dir {
        return false;
    }

    let mut mentions_git = false;
    let mut mentions_init_or_clone = false;
    for tok in tokens {
        match tok {
            NsToken::Str { value, .. } => {
                let trimmed = value.trim_ascii();
                if trimmed == "git" || trimmed.ends_with("/git") || trimmed.ends_with("\\git") {
                    mentions_git = true;
                }
                if trimmed == "init" || trimmed == "clone" {
                    mentions_init_or_clone = true;
                }
                if value.contains("git init") || value.contains("git clone") {
                    return true;
                }
            }
            NsToken::Ident(name) => {
                if name.eq_ignore_ascii_case("repo") || name.to_ascii_lowercase().contains("git") {
                    mentions_git = true;
                }
                if matches!(name.as_str(), "init" | "init_repository" | "clone_from") {
                    mentions_init_or_clone = true;
                }
            }
            _ => {}
        }
    }
    mentions_git && mentions_init_or_clone
}

fn is_safe_relative_path_segment(s: &str) -> bool {
    if s.is_empty() || s.starts_with(['/', '\\', '~']) || s.as_bytes().get(1) == Some(&b':') {
        return false;
    }
    !s.split(['/', '\\']).any(|part| part == "..")
}

fn is_null_literal(s: &str) -> bool {
    s.is_empty() || s == "/dev/null" || s.eq_ignore_ascii_case("nul")
}

/// Unwrap outer parentheses and benign path-to-string wrappers
/// (`str(...)`, `os.fspath(...)`, `Path(...)`, `pathlib.Path(...)`).
fn unwrap_value_wrappers(mut expr: &[NsToken]) -> &[NsToken] {
    loop {
        if expr.len() >= 2
            && expr.first() == Some(&NsToken::Punct('('))
            && matching_close(expr, 0) == Some(expr.len() - 1)
        {
            expr = &expr[1..expr.len() - 1];
            continue;
        }
        // `str(x)`, `Path(x)`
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

fn is_safe_temp_base(expr: &[NsToken], temp_vars: &HashSet<String>) -> bool {
    let expr = unwrap_value_wrappers(expr);
    if expr.len() == 1 {
        return matches!(&expr[0], NsToken::Ident(v) if temp_vars.contains(v));
    }
    if expr.len() == 3
        && matches!(&expr[0], NsToken::Ident(v) if temp_vars.contains(v))
        && expr[1] == NsToken::Punct('.')
        && matches!(&expr[2], NsToken::Ident(attr) if attr == "name")
    {
        return true;
    }
    if expr.len() == 5
        && matches!(&expr[0], NsToken::Ident(v) if temp_vars.contains(v))
        && expr[1] == NsToken::Punct('.')
        && matches!(&expr[2], NsToken::Ident(m) if matches!(m.as_str(), "as_posix" | "resolve"))
        && expr[3] == NsToken::Punct('(')
        && expr[4] == NsToken::Punct(')')
    {
        return true;
    }
    false
}

/// Whether `expr` is provably either the null device (`os.devnull`, `/dev/null`,
/// `NUL`, empty) or a path inside a test-created temporary directory with no
/// `..` traversal.
fn is_safe_non_shell_value(expr: &[NsToken], temp_vars: &HashSet<String>) -> bool {
    let expr = unwrap_value_wrappers(expr);
    if expr.is_empty() {
        return false;
    }

    // Handle Python ternary `<a> if <cond> else <b>`: both branches must be safe.
    if let Some((if_pos, else_pos)) = find_top_level_ternary(expr) {
        return is_safe_non_shell_value(&expr[..if_pos], temp_vars)
            && is_safe_non_shell_value(&expr[else_pos + 1..], temp_vars);
    }

    // 1. Null device constants/literals.
    if expr.len() == 1 {
        if let NsToken::Str {
            value,
            is_fstring,
            is_backtick: false,
        } = &expr[0]
        {
            if !is_fstring && is_null_literal(value) {
                return true;
            }
            if *is_fstring {
                return is_safe_fstring_temp_path(value, temp_vars);
            }
            return false;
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

    // 2. Direct temp-path variable (or `.name` / `.as_posix()` / `.resolve()`).
    if is_safe_temp_base(expr, temp_vars) {
        return true;
    }

    // 3. `Path` `/` join chain: `<base> / "seg1" [/ "seg2" ...]`
    let slash_parts = split_top_level(expr, &NsToken::Punct('/'));
    if slash_parts.len() >= 2 {
        return is_safe_temp_base(slash_parts[0], temp_vars)
            && slash_parts[1..]
                .iter()
                .all(|part| is_safe_segment_expr(part));
    }

    // 4. String concatenation `<base> + "/gitconfig"`
    let plus_parts = split_top_level(expr, &NsToken::Punct('+'));
    if plus_parts.len() == 2 && is_safe_temp_base(plus_parts[0], temp_vars) {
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

    // 5. `os.path.join(<base>, <seg>...)`, `path.join(<base>, ...)`,
    //    `<base>.join(<seg>...)`, `<base>.joinpath(<seg>...)`
    is_safe_join_call(expr, temp_vars)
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

fn is_safe_join_call(expr: &[NsToken], temp_vars: &HashSet<String>) -> bool {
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
        return is_safe_temp_base(args[0], temp_vars)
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
        return is_safe_temp_base(base, temp_vars)
            && args.iter().all(|arg| is_safe_segment_expr(arg));
    }
    false
}

fn is_safe_fstring_temp_path(template: &str, temp_vars: &HashSet<String>) -> bool {
    let Some(rest) = template.strip_prefix('{') else {
        return false;
    };
    let Some((var, after)) = rest.split_once('}') else {
        return false;
    };
    if !temp_vars.contains(var.trim_ascii()) {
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

fn expr_creates_temp_path(expr: &[NsToken]) -> bool {
    expr.iter().any(|tok| {
        matches!(
            tok,
            NsToken::Ident(n)
                if matches!(
                    n.as_str(),
                    "TemporaryDirectory"
                        | "mkdtemp"
                        | "NamedTemporaryFile"
                        | "mkstemp"
                        | "mkdtempSync"
                        | "mktmpdir"
                        | "tempdir"
                )
        )
    })
}

/// Collect variables provably bound to test-created temporary directories or
/// files (and never reassigned to a non-temp path).
fn collect_non_shell_temp_vars(tokens: &[NsToken]) -> HashSet<String> {
    let (mut temp_vars, helper_defs) = collect_temp_seeds_and_helpers(tokens);
    let assignments = collect_top_level_assignments(tokens, &mut temp_vars);

    // Fixed-point propagation of derived temp paths and helper parameters.
    for _ in 0..4 {
        let mut changed = false;
        for (var, rhs) in &assignments {
            if !temp_vars.contains(var) && is_safe_non_shell_value(rhs, &temp_vars) {
                temp_vars.insert(var.clone());
                changed = true;
            }
        }
        for (fn_name, params, is_method) in &helper_defs {
            let promoted =
                promote_safe_helper_params(tokens, fn_name, params, *is_method, &temp_vars);
            for p in promoted {
                if temp_vars.insert(p) {
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }

    // Fail closed: if any variable is assigned a non-temp value anywhere in
    // the file, remove it from `temp_vars`.
    let mut poisoned = HashSet::new();
    for (var, rhs) in &assignments {
        if !is_safe_non_shell_value(rhs, &temp_vars) {
            poisoned.insert(var.clone());
        }
    }
    for bad in poisoned {
        temp_vars.remove(&bad);
    }

    temp_vars
}

type HelperDef = (String, Vec<String>, bool);

fn collect_temp_seeds_and_helpers(tokens: &[NsToken]) -> (HashSet<String>, Vec<HelperDef>) {
    let mut seeds = HashSet::new();
    let mut helper_defs = Vec::new();
    for idx in 0..tokens.len() {
        if tokens[idx] == NsToken::Ident("def".to_string()) {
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
            for p in &params {
                if matches!(p.as_str(), "tmp_path" | "tmpdir") {
                    seeds.insert(p.clone());
                }
            }
            if !fn_name.starts_with("test_") {
                let is_method = params
                    .first()
                    .is_some_and(|p| matches!(p.as_str(), "self" | "cls"));
                helper_defs.push((fn_name.clone(), params, is_method));
            }
        } else if tokens[idx] == NsToken::Ident("with".to_string()) {
            let mut cur = idx + 1;
            let mut has_temp = false;
            while cur < tokens.len()
                && !matches!(tokens[cur], NsToken::Newline | NsToken::Punct(':'))
            {
                if matches!(
                    &tokens[cur],
                    NsToken::Ident(n)
                        if matches!(n.as_str(), "TemporaryDirectory" | "NamedTemporaryFile")
                ) {
                    has_temp = true;
                }
                if has_temp && tokens[cur] == NsToken::Ident("as".to_string()) {
                    if let Some(var_idx) = next_non_nl(tokens, cur + 1) {
                        if let NsToken::Ident(var) = &tokens[var_idx] {
                            seeds.insert(var.clone());
                        }
                    }
                    has_temp = false;
                }
                cur += 1;
            }
        }
    }
    (seeds, helper_defs)
}

fn collect_top_level_assignments(
    tokens: &[NsToken],
    seeds: &mut HashSet<String>,
) -> Vec<(String, Vec<NsToken>)> {
    let mut assignments = Vec::new();
    let mut depth = 0usize;
    for idx in 0..tokens.len() {
        match &tokens[idx] {
            NsToken::Punct('(' | '[' | '{') => depth += 1,
            NsToken::Punct(')' | ']' | '}') => depth = depth.saturating_sub(1),
            NsToken::Punct('=') if depth == 0 => {
                let Some(lhs) = prev_non_nl(tokens, idx) else {
                    continue;
                };
                if let NsToken::Ident(var) = &tokens[lhs] {
                    if prev_non_nl(tokens, lhs).is_some_and(|p| tokens[p] == NsToken::Punct('.')) {
                        continue;
                    }
                    let rhs = collect_expr_tokens(tokens, idx + 1);
                    if expr_creates_temp_path(&rhs) {
                        seeds.insert(var.clone());
                    } else {
                        assignments.push((var.clone(), rhs));
                    }
                }
            }
            _ => {}
        }
    }
    assignments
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

/// Promote a helper function's parameter into `temp_vars` ONLY when the helper
/// is called at least once in the file and EVERY call passes a provably safe
/// null/temp expression for that parameter.
fn promote_safe_helper_params(
    tokens: &[NsToken],
    fn_name: &str,
    params: &[String],
    is_method: bool,
    temp_vars: &HashSet<String>,
) -> Vec<String> {
    let mut call_sites: Vec<(bool, Vec<&[NsToken]>)> = Vec::new();
    for idx in 0..tokens.len() {
        let NsToken::Ident(name) = &tokens[idx] else {
            continue;
        };
        if name != fn_name {
            continue;
        }
        // Skip the `def fn_name(...)` declaration itself.
        if prev_non_nl(tokens, idx).is_some_and(|p| tokens[p] == NsToken::Ident("def".to_string()))
        {
            continue;
        }
        let Some(open) = next_non_nl(tokens, idx + 1) else {
            continue;
        };
        if tokens[open] != NsToken::Punct('(') {
            continue;
        }
        let Some(close) = matching_close(tokens, open) else {
            continue;
        };
        let called_as_method =
            prev_non_nl(tokens, idx).is_some_and(|p| tokens[p] == NsToken::Punct('.'));
        let args = split_top_level(&tokens[open + 1..close], &NsToken::Punct(','));
        call_sites.push((called_as_method, args));
    }

    if call_sites.is_empty() {
        return Vec::new();
    }

    let mut promoted = Vec::new();
    for (param_idx, param_name) in params.iter().enumerate() {
        if matches!(param_name.as_str(), "self" | "cls") {
            continue;
        }
        let all_calls_safe = call_sites.iter().all(|(called_as_method, args)| {
            let effective_pos = if is_method && *called_as_method {
                param_idx.saturating_sub(1)
            } else {
                param_idx
            };
            // Check keyword arg `param_name=<expr>` first, then positional arg.
            for arg in args {
                if arg.len() >= 3
                    && arg[0] == NsToken::Ident(param_name.clone())
                    && arg[1] == NsToken::Punct('=')
                {
                    return is_safe_non_shell_value(&arg[2..], temp_vars);
                }
            }
            args.get(effective_pos)
                .filter(|arg| !(arg.len() >= 2 && arg[1] == NsToken::Punct('=')))
                .is_some_and(|arg| is_safe_non_shell_value(arg, temp_vars))
        });
        if all_calls_safe {
            promoted.push(param_name.clone());
        }
    }
    promoted
}

/// Whether all `GIT_CONFIG*` overrides in a non-shell script are isolated
/// `GIT_CONFIG_GLOBAL` overrides inside a genuine test file acting on an
/// isolated temporary repository.
pub(super) fn is_isolated_non_shell_test(
    path: &Path,
    lang: NonShellLang,
    tokens: &[NsToken],
    overrides: &[EnvOverride],
) -> bool {
    if overrides.is_empty()
        || !overrides.iter().all(|ov| ov.var == "GIT_CONFIG_GLOBAL")
        || !is_test_file_path(path)
        || !has_non_shell_test_structure(lang, tokens)
        || !acts_on_isolated_temp_repo_non_shell(tokens)
    {
        return false;
    }
    let temp_vars = collect_non_shell_temp_vars(tokens);
    overrides.iter().all(|ov| {
        if let Some(raw) = &ov.raw_shell_value {
            is_safe_shell_config_value(raw, &temp_vars)
        } else {
            is_safe_non_shell_value(&ov.value_tokens, &temp_vars)
        }
    })
}

fn strip_outer_quotes(mut s: &str) -> &str {
    loop {
        if let Some(inner) = s
            .strip_prefix('"')
            .and_then(|r| r.strip_suffix('"'))
            .or_else(|| s.strip_prefix('\'').and_then(|r| r.strip_suffix('\'')))
        {
            s = inner;
        } else {
            return s;
        }
    }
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

fn acts_on_isolated_temp_repo_shell(body: &str) -> bool {
    let mut has_mktemp = false;
    let mut has_git_repo_init = false;
    for raw_line in body.split('\n') {
        let line = raw_line.trim_ascii();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.contains("mktemp") {
            has_mktemp = true;
        }
        if line.contains("git init")
            || line.contains("git clone")
            || (line.contains("git ") && (line.contains(" init") || line.contains(" clone")))
        {
            has_git_repo_init = true;
        }
    }
    has_mktemp && has_git_repo_init
}

fn collect_shell_temp_vars(body: &str) -> HashSet<String> {
    let mut temp_vars = HashSet::new();
    let mut poisoned = HashSet::new();
    for raw_line in body.split('\n') {
        let line = raw_line.trim_ascii();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line
            .strip_prefix("local ")
            .or_else(|| line.strip_prefix("readonly "))
            .or_else(|| line.strip_prefix("export "))
            .map_or(line, str::trim_ascii_start);
        let Some((lhs, rhs)) = line.split_once('=') else {
            continue;
        };
        if lhs.is_empty() || !lhs.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            continue;
        }
        let rhs_trim = strip_outer_quotes(rhs.trim_ascii());
        if rhs_trim.starts_with("$(mktemp") || rhs_trim.starts_with("`mktemp") {
            temp_vars.insert(lhs.to_string());
        } else if temp_vars.contains(lhs) {
            poisoned.insert(lhs.to_string());
        }
    }
    for bad in poisoned {
        temp_vars.remove(&bad);
    }
    temp_vars
}

fn is_safe_shell_config_value(raw: &str, temp_vars: &HashSet<String>) -> bool {
    let val = strip_outer_quotes(raw.trim_ascii());
    if is_null_literal(val) {
        return true;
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

/// Whether all `GIT_CONFIG*` overrides in a shell script are isolated
/// `GIT_CONFIG_GLOBAL` overrides inside a genuine test script acting on an
/// isolated temporary repository.
pub(super) fn is_isolated_shell_test(
    path: &Path,
    body: &str,
    overrides: &[(String, String)],
) -> bool {
    if overrides.is_empty()
        || !overrides.iter().all(|(var, _)| var == "GIT_CONFIG_GLOBAL")
        || !is_test_file_path(path)
        || !has_shell_test_structure(body)
        || !acts_on_isolated_temp_repo_shell(body)
    {
        return false;
    }
    let temp_vars = collect_shell_temp_vars(body);
    overrides
        .iter()
        .all(|(_, val)| is_safe_shell_config_value(val, &temp_vars))
}
