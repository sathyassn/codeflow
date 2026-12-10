//! Every `git` process codeflow starts is built by `codeflow_core::git`
//! (TSK-141 AC-4, SPC-013 R-85 as amended), so a hook git fires during a
//! codeflow command runs that same binary. A spawn written as
//! `Command::new("git")`, or as `Command::new(program)` where `program`
//! may hold git, would dispatch its hooks by PATH again.
//!
//! The scan reads each production source as Rust tokens, as rustc does:
//! CRLF line ends are read as LF, comments are dropped wherever they fall,
//! a raw identifier (`r#new`) is the identifier, and string literals are
//! decoded by Rust's escape rules (`\x`, `\u{…}` with underscores, raw
//! strings, line continuations). A literal the scan cannot decode is
//! refused, never read as some other program. It enforces a supported
//! subset, in which every spawn is written `…Command::new(ARG)` or
//! `<…Command>::new(ARG)`, and judges each argument. A literal that names
//! git (`git`, `git.exe`, `/usr/bin/git` and the like) or a `git-*` program
//! (`git-clone`, `git-upload-pack`) is refused. Any other
//! argument that is not one literal must be listed in [`DYNAMIC`] with the
//! reason it never holds git, so a new spawn built from a value has to be
//! looked at. Every other form that would hide a spawn from that reading
//! is refused outright: renaming `Command` on import, a type alias of it
//! (parenthesized or not), generic arguments after it (`Command::<>`),
//! the constructor taken as a value, and a macro that builds
//! `$name::new` or `<$name>::new` from a metavariable.
//!
//! Outside the subset, and so not seen: a procedural macro that assembles
//! the name, and a process API other than `Command` (no production source
//! uses one). A shell that runs git from its own script text, such as a
//! test target the runner starts through `sh -c`, is the user's command,
//! not one codeflow builds.

//! Fixture guards use decoded Rust tokens. Clones live only in the private
//! fixture helper: a literal that can carry a clone invocation (see
//! [`clone_invocation`]) is refused elsewhere, and prose that only names a
//! clone is not. Environment exceptions bind normalized call spans and counts.
//! Runtime string assembly, procedural macros, a child program that clones on
//! its own, and environment changes by external programs remain outside the
//! scans. The non-Rust scope check excludes the live-host scripts/proofs prototype.

use std::path::{Path, PathBuf};

/// Spawns whose program is not a literal: (file under `crates/`, the
/// argument with whitespace removed, how many, why it never holds git).
const DYNAMIC: &[(&str, &str, usize, &str)] = &[
    (
        "codeflow-core/src/security/outward.rs",
        "shell",
        2,
        "the directory-prefix differential test runs `<prefix>; pwd` under the installed bash and zsh in a disposable fixture, never git (TSK-302)",
    ),
    (
        "codeflow-core/src/security/interpreter.rs",
        "shell",
        1,
        "the cd hook test runs a `cd` function and a `chpwd` hook under the installed bash and zsh in a disposable fixture, never git (TSK-397)",
    ),
    (
        "codeflow-core/src/security/interpreter.rs",
        "std::env::current_exe().unwrap()",
        2,
        "tests re-running their own binary with an inherited CDPATH (TSK-397)",
    ),
    (
        "codeflow-cli/src/cmd/ci/base_checks.rs",
        "&interpreter",
        1,
        "a declared base check's interpreter, a bare name found on PATH that `base_checks::parse` refuses when it is git or a git- program, so the spawn runs the project's script, never git (TSK-1103)",
    ),
    (
        "codeflow-core/src/git/ci.rs",
        "gh_program()",
        2,
        "the two `gh` spawns take their program from `gh_program()`, which is `gh`, or in a unit test a fake `gh` script, never git (TSK-1156)",
    ),
    (
        "codeflow-core/src/doctor/mod.rs",
        "std::env::current_exe().unwrap()",
        1,
        "permission fixture tests re-running their own binary with an isolated TMPDIR",
    ),
    (
        "codeflow-core/src/ids/git.rs",
        "std::env::current_exe().unwrap()",
        2,
        "a test re-running its own binary with an isolated process environment",
    ),
    (
        "codeflow-core/src/ids/issue.rs",
        "std::env::current_exe().unwrap()",
        2,
        "a test re-running its own binary with an isolated process environment",
    ),
    (
        "codeflow-core/src/hooks/git_hook.rs",
        "std::env::current_exe().unwrap()",
        1,
        "a test re-running its own binary so one probe can set umask 000 in a process of its own (TSK-412)",
    ),
    (
        "codeflow-core/src/hooks/ref_authority.rs",
        "std::env::current_exe().unwrap()",
        1,
        "a test re-running its own binary with an isolated process environment",
    ),
    (
        "codeflow-core/src/hooks/git_guard.rs",
        "std::env::current_exe().unwrap()",
        4,
        "tests re-running their own binary with an isolated process environment",
    ),
    (
        "codeflow-core/src/security/deletion.rs",
        "std::env::current_exe().unwrap()",
        1,
        "a test re-running its own binary without HOME",
    ),
    (
        "codeflow-cli/src/cmd/mod.rs",
        "std::env::current_exe().unwrap()",
        1,
        "a test re-running its own binary from a removed working directory",
    ),
    (
        "codeflow-core/src/hooks/conflict_markers.rs",
        "std::env::current_exe().unwrap()",
        1,
        "a test re-running its own binary with an isolated process environment",
    ),
    (
        "codeflow-core/src/git/remote_query.rs",
        "std::env::current_exe().unwrap()",
        3,
        "tests re-running their own binary for empty answers, SSH config and URL rewrites",
    ),
    (
        "codeflow-core/src/git/remote_identity.rs",
        "program",
        1,
        "TSK-1184 ssh_endpoint runs the ssh found on PATH, an SSH client and never git",
    ),
    (
        "codeflow-present/src/responses.rs",
        "std::env::current_exe().unwrap()",
        1,
        "a test re-running its own test binary as the crashing child",
    ),
    (
        "codeflow-core/src/git/mod.rs",
        "program",
        1,
        "the git constructor itself",
    ),
    (
        "codeflow-core/src/remote.rs",
        "gh",
        1,
        "the gh client",
    ),
    (
        "codeflow-core/src/remote.rs",
        "path",
        1,
        "a test's fake gh shim",
    ),
    (
        "codeflow-core/src/release_local.rs",
        "PYTHON",
        3,
        "the python3 interpreter",
    ),
    (
        "codeflow-core/src/testing/runner/mod.rs",
        "executable",
        1,
        "powershell.exe or pwsh",
    ),
    (
        "codeflow-core/src/testing/doctor/mod.rs",
        "cmd",
        1,
        "a fixed list of test-runner probes, none of them git",
    ),
    (
        "codeflow-core/src/scaffold/state.rs",
        "std::env::current_exe().unwrap()",
        1,
        "a test re-running its own binary",
    ),
    (
        "codeflow-core/src/testing/runner/mod.rs",
        "std::env::current_exe().unwrap()",
        1,
        "a Windows test re-running its own binary as the gate",
    ),
    (
        "codeflow-cli/src/cmd/present.rs",
        "executable",
        3,
        "this codeflow binary, as the service and its test canaries",
    ),
    (
        "codeflow-cli/src/cmd/push_set.rs",
        "exe",
        1,
        "this codeflow binary",
    ),
    (
        "codeflow-core/src/hooks/gitleaks.rs",
        "&path",
        1,
        "the gitleaks binary, run for its version only after its checksum matched the pin (TSK-412)",
    ),
    (
        "codeflow-core/src/hooks/gitleaks.rs",
        "&verified.path",
        1,
        "the verified gitleaks binary over the staged diff; the git diff it starts runs no hook (TSK-412)",
    ),
    (
        "codeflow-present/src/platform.rs",
        "executable",
        2,
        "the restricted constructor (browser and /bin/ps) and a test re-run",
    ),
];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

/// One Rust token, as far as the scan needs: comments and whitespace are
/// gone and a string literal holds its decoded value.
#[derive(Debug, Clone, PartialEq)]
enum Token {
    Ident(String),
    Punct(char),
    Str(String),
    /// A string literal Rust's escape rules do not decode, as written.
    Undecodable(String),
    /// A number or character literal, or a lifetime.
    Other(String),
}

impl Token {
    /// The token as written, for listing a dynamic argument.
    fn text(&self) -> String {
        match self {
            Token::Ident(text) | Token::Other(text) | Token::Undecodable(text) => text.clone(),
            Token::Punct(c) => c.to_string(),
            Token::Str(value) => format!("{value:?}"),
        }
    }

    fn is(&self, word: &str) -> bool {
        matches!(self, Token::Ident(text) if text == word)
    }

    fn punct(&self, c: char) -> bool {
        *self == Token::Punct(c)
    }
}

fn ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The tokens of `text`.
fn tokens(text: &str) -> Vec<Token> {
    // rustc reads a CRLF line end as LF, inside literals too.
    let chars: Vec<char> = text.replace("\r\n", "\n").chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let at = |n: usize| chars.get(i + n).copied();
        if c.is_whitespace() {
            i += 1;
        } else if c == '/' && at(1) == Some('/') {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && at(1) == Some('*') {
            let mut depth = 0_usize;
            while i < chars.len() {
                if chars[i] == '/' && chars.get(i + 1) == Some(&'*') {
                    depth += 1;
                    i += 2;
                } else if chars[i] == '*' && chars.get(i + 1) == Some(&'/') {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
        } else if let Some((value, next)) = raw_string(&chars, i) {
            out.push(Token::Str(value));
            i = next;
        } else if c == 'r'
            && at(1) == Some('#')
            && at(2).is_some_and(|n| ident_char(n) && !n.is_ascii_digit())
            && !(i > 0 && ident_char(chars[i - 1]))
        {
            // A raw identifier is the identifier.
            let start = i + 2;
            i = start;
            while i < chars.len() && ident_char(chars[i]) {
                i += 1;
            }
            out.push(Token::Ident(chars[start..i].iter().collect()));
        } else if c == '"' || (c == 'b' && at(1) == Some('"')) {
            let open = if c == 'b' { i + 1 } else { i };
            let (value, next) = string(&chars, open, c == 'b');
            out.push(match value {
                Some(value) => Token::Str(value),
                None => Token::Undecodable(chars[open..next.min(chars.len())].iter().collect()),
            });
            i = next;
        } else if c == '\'' {
            // A character literal, or a lifetime.
            let end = if at(1) == Some('\\') {
                (i + 2..chars.len()).find(|&j| chars[j] == '\'')
            } else if at(2) == Some('\'') {
                Some(i + 2)
            } else {
                None
            };
            if let Some(end) = end {
                out.push(Token::Other(chars[i..=end].iter().collect()));
                i = end + 1;
            } else {
                out.push(Token::Punct('\''));
                i += 1;
            }
        } else if ident_char(c) {
            let start = i;
            while i < chars.len() && ident_char(chars[i]) {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            if c.is_ascii_digit() {
                out.push(Token::Other(word));
            } else {
                out.push(Token::Ident(word));
            }
        } else {
            out.push(Token::Punct(c));
            i += 1;
        }
    }
    out
}

/// A raw string (`r"…"`, `r#"…"#`, `br"…"`) at `chars[i]`: its value and
/// the index after it.
fn raw_string(chars: &[char], i: usize) -> Option<(String, usize)> {
    if i > 0 && ident_char(chars[i - 1]) {
        return None;
    }
    let r = match (chars.get(i), chars.get(i + 1)) {
        (Some('r'), _) => i,
        (Some('b'), Some('r')) => i + 1,
        _ => return None,
    };
    let hashes = chars[r + 1..].iter().take_while(|&&c| c == '#').count();
    let open = r + 1 + hashes;
    if chars.get(open) != Some(&'"') {
        return None;
    }
    let mut j = open + 1;
    while j < chars.len()
        && !(chars[j] == '"' && (1..=hashes).all(|h| chars.get(j + h) == Some(&'#')))
    {
        j += 1;
    }
    Some((
        chars[open + 1..j.min(chars.len())].iter().collect(),
        j + 1 + hashes,
    ))
}

/// A string literal opening at `chars[open]`, decoded by Rust's escape
/// rules, and the index after it; `None` for a value those rules do not
/// give (an unknown escape, a bad `\x` or `\u{…}`, no closing quote). A
/// byte string takes any `\x` byte and no `\u{…}`.
fn string(chars: &[char], open: usize, bytes: bool) -> (Option<String>, usize) {
    let mut value = String::new();
    let mut ok = true;
    let mut j = open + 1;
    while j < chars.len() && chars[j] != '"' {
        if chars[j] != '\\' {
            value.push(chars[j]);
            j += 1;
            continue;
        }
        let escaped = chars.get(j + 1).copied();
        j += 2;
        match escaped {
            Some('n') => value.push('\n'),
            Some('r') => value.push('\r'),
            Some('t') => value.push('\t'),
            Some('0') => value.push('\0'),
            Some(c @ ('\\' | '\'' | '"')) => value.push(c),
            Some('x') => {
                let hex: String = chars[j.min(chars.len())..(j + 2).min(chars.len())]
                    .iter()
                    .collect();
                match u8::from_str_radix(&hex, 16) {
                    Ok(byte) if hex.len() == 2 && (bytes || byte <= 0x7f) => {
                        value.push(char::from(byte));
                    }
                    _ => ok = false,
                }
                j += 2;
            }
            Some('u') if !bytes => {
                let close = (j..chars.len()).find(|&k| chars[k] == '}');
                let digits: Option<String> = close.and_then(|close| {
                    (chars.get(j) == Some(&'{')).then(|| chars[j + 1..close].iter().collect())
                });
                let decoded = digits.and_then(|digits: String| {
                    let hex: String = digits.chars().filter(|c| *c != '_').collect();
                    let well_formed = !digits.starts_with('_') && (1..=6).contains(&hex.len());
                    u32::from_str_radix(&hex, 16)
                        .ok()
                        .filter(|_| well_formed)
                        .and_then(char::from_u32)
                });
                match decoded {
                    Some(c) => value.push(c),
                    None => ok = false,
                }
                j = close.map_or(chars.len(), |close| close + 1);
            }
            // A line continuation drops the newline and the blanks after it.
            Some('\n') => {
                while j < chars.len() && chars[j].is_whitespace() {
                    j += 1;
                }
            }
            _ => ok = false,
        }
    }
    if j >= chars.len() {
        ok = false;
    }
    (ok.then_some(value), j + 1)
}

/// Whether `toks[at..]` starts with `::new`.
fn at_new(toks: &[Token], at: usize) -> bool {
    matches!(toks.get(at..at + 3), Some([a, b, new]) if a.punct(':') && b.punct(':') && new.is("new"))
}

/// Each `Command::new(...)` or `<…Command>::new(...)` in `toks`: its
/// argument as written, with the literal's value when it is one string.
fn spawns(toks: &[Token]) -> Vec<(String, Option<String>)> {
    let mut found = Vec::new();
    for (k, tok) in toks.iter().enumerate() {
        if !tok.is("Command") {
            continue;
        }
        let new = if at_new(toks, k + 1) {
            k + 4
        } else if toks.get(k + 1).is_some_and(|t| t.punct('>')) && at_new(toks, k + 2) {
            k + 5
        } else {
            continue;
        };
        if !toks.get(new).is_some_and(|t| t.punct('(')) {
            continue;
        }
        let mut depth = 0_usize;
        let mut end = toks.len();
        for (j, t) in toks.iter().enumerate().skip(new) {
            if t.punct('(') {
                depth += 1;
            } else if t.punct(')') {
                depth -= 1;
                if depth == 0 {
                    end = j;
                    break;
                }
            }
        }
        let argument = &toks[new + 1..end];
        let text: String = argument.iter().map(Token::text).collect();
        let value = match argument {
            [Token::Str(value)] => Some(value.clone()),
            _ => None,
        };
        found.push((text, value));
    }
    found
}

/// The forms that would hide a spawn from [`spawns`].
fn hidden_spawns(file: &str, toks: &[Token]) -> Vec<String> {
    let mut out = Vec::new();
    for (k, tok) in toks.iter().enumerate() {
        let next = |n: usize| toks.get(k + n);
        if tok.is("Command") && next(1).is_some_and(|t| t.is("as")) {
            out.push(format!(
                "{file}: renames Command on import, which hides its spawns"
            ));
        }
        let new = if at_new(toks, k + 1) {
            Some(k + 4)
        } else if next(1).is_some_and(|t| t.punct('>')) && at_new(toks, k + 2) {
            Some(k + 5)
        } else {
            None
        };
        if let Some(new) = new.filter(|_| tok.is("Command")) {
            if !toks.get(new).is_some_and(|t| t.punct('(')) {
                out.push(format!(
                    "{file}: takes Command::new as a value, which hides its spawns"
                ));
            }
        } else if tok.is("Command") {
            // Generic arguments between `Command` and `::new` hide it.
            let generic = |at: usize| matches!(toks.get(at..at + 3), Some([a, b, c]) if a.punct(':') && b.punct(':') && c.punct('<'));
            if generic(k + 1) || (next(1).is_some_and(|t| t.punct('>')) && generic(k + 2)) {
                out.push(format!(
                    "{file}: Command::<…> is outside what the scan reads"
                ));
            }
        }
        let metavariable_new =
            at_new(toks, k + 2) || (next(2).is_some_and(|t| t.punct('>')) && at_new(toks, k + 3));
        if tok.punct('$') && matches!(next(1), Some(Token::Ident(_))) && metavariable_new {
            out.push(format!(
                "{file}: a macro builds a constructor from a metavariable, which hides its spawns"
            ));
        }
        if let Token::Undecodable(text) = tok {
            out.push(format!(
                "{file}: the string literal {text} is not one the scan can decode"
            ));
        }
        if tok.is("type") && matches!(next(1), Some(Token::Ident(_))) {
            let Some(eq) = toks[k..].iter().position(|t| t.punct('=') || t.punct(';')) else {
                continue;
            };
            // Parentheses around a type change nothing.
            let rhs: Vec<&Token> = toks[k + eq + 1..]
                .iter()
                .take_while(|t| !t.punct(';'))
                .filter(|t| !t.punct('(') && !t.punct(')'))
                .collect();
            let path = rhs
                .iter()
                .all(|t| matches!(t, Token::Ident(_)) || t.punct(':'));
            if toks[k + eq].punct('=') && path && rhs.last().is_some_and(|t| t.is("Command")) {
                out.push(format!("{file}: aliases Command, which hides its spawns"));
            }
        }
    }
    out
}

/// Whether a program name runs git: its last path part, without an
/// extension, is `git`.
fn names_git(program: &str) -> bool {
    names_program(program, "git")
}

/// Whether a program name starts a git process: `git` itself, or a `git-*`
/// program, which is git's own command (`git-clone` in git's exec path) or
/// a helper git dispatches (`git-upload-pack`).
fn names_git_process(program: &str) -> bool {
    let stem = program_stem(program);
    names_git(stem)
        || stem
            .get(..4)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("git-"))
}

/// Whether `program`'s last path part, without an extension, is `name`.
fn names_program(program: &str, name: &str) -> bool {
    program_stem(program).eq_ignore_ascii_case(name)
}

/// A program's last path part, without an extension.
fn program_stem(program: &str) -> &str {
    let file = program.rsplit(['/', '\\']).next().unwrap_or(program);
    file.split('.').next().unwrap_or(file)
}

/// Why `text`, read as the file `file`, breaks the contract.
fn violations(file: &str, text: &str) -> Vec<String> {
    let toks = tokens(text);
    let mut out = hidden_spawns(file, &toks);
    let mut dynamic: Vec<(String, usize)> = Vec::new();
    for (argument, value) in spawns(&toks) {
        match value {
            Some(program) if names_git_process(&program) => out.push(format!(
                "{file}: Command::new({argument}) starts git; use codeflow_core::git"
            )),
            Some(_) => {}
            None => match dynamic.iter_mut().find(|(a, _)| *a == argument) {
                Some((_, n)) => *n += 1,
                None => dynamic.push((argument, 1)),
            },
        }
    }
    for (argument, count) in dynamic {
        let listed = DYNAMIC
            .iter()
            .find(|(f, a, _, _)| *f == file && *a == argument);
        match listed {
            Some((_, _, expected, _)) if *expected == count => {}
            Some((_, _, expected, _)) => out.push(format!(
                "{file}: Command::new({argument}) appears {count} times, listed {expected}"
            )),
            None => out.push(format!(
                "{file}: Command::new({argument}) builds a program from a value; \
                 spawn git through codeflow_core::git, or list it in DYNAMIC with \
                 the reason it never holds git"
            )),
        }
    }
    out
}

#[test]
fn every_git_process_is_built_by_the_one_constructor() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut files = Vec::new();
    for krate in ["codeflow-core", "codeflow-cli", "codeflow-present"] {
        rust_files(&crates.join(krate).join("src"), &mut files);
    }
    assert!(
        files.contains(&crates.join("codeflow-core/src/git/mod.rs")),
        "the constructor moved"
    );
    let mut offenders = Vec::new();
    let mut seen = Vec::new();
    for file in &files {
        let name = file
            .strip_prefix(crates)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let text = std::fs::read_to_string(file).unwrap();
        offenders.extend(violations(&name, &text));
        seen.extend(
            spawns(&tokens(&text))
                .into_iter()
                .filter(|(_, value)| value.is_none())
                .map(|(argument, _)| (name.clone(), argument)),
        );
    }
    for (file, argument, _, _) in DYNAMIC {
        if !seen.iter().any(|(f, a)| f == file && a == argument) {
            offenders.push(format!(
                "{file}: DYNAMIC lists Command::new({argument}), which is gone"
            ));
        }
    }
    assert!(offenders.is_empty(), "{}", offenders.join("\n"));
}

/// The closing delimiter of a Rust token group.
fn group_end(toks: &[Token], start: usize) -> usize {
    let mut depth = 0_usize;
    for (index, token) in toks.iter().enumerate().skip(start) {
        if token.punct('[') || token.punct('(') || token.punct('{') {
            depth += 1;
        } else if token.punct(']') || token.punct(')') || token.punct('}') {
            depth -= 1;
            if depth == 0 {
                return index;
            }
        }
    }
    panic!("unclosed Rust token group");
}

/// Comma-separated expressions, retaining nested calls/indexing as one argument.
fn arguments(toks: &[Token]) -> Vec<&[Token]> {
    let mut args = Vec::new();
    let mut start = 0;
    let mut index = 0;
    while index < toks.len() {
        if toks[index].punct('[') || toks[index].punct('(') || toks[index].punct('{') {
            index = group_end(toks, index);
        } else if toks[index].punct(',') {
            args.push(&toks[start..index]);
            start = index + 1;
        }
        index += 1;
    }
    if start < toks.len() {
        args.push(&toks[start..]);
    }
    args
}

fn literal(toks: &[Token]) -> Option<&str> {
    match toks {
        [Token::Str(value)] => Some(value),
        _ => None,
    }
}

fn fixture_sources() -> (PathBuf, Vec<PathBuf>) {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf();
    let mut files = Vec::new();
    for entry in std::fs::read_dir(&crates).unwrap() {
        let krate = entry.unwrap().path();
        for area in ["src", "tests", "examples"] {
            let dir = krate.join(area);
            if dir.is_dir() {
                rust_files(&dir, &mut files);
            }
        }
    }
    files.sort();
    (crates, files)
}

#[derive(Debug)]
struct Allowance<'a> {
    file: &'a str,
    span: &'a str,
    count: usize,
    reason: &'a str,
}

fn allowances(table: &str) -> Vec<Allowance<'_>> {
    table
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let fields: Vec<_> = line.splitn(4, '\t').collect();
            assert_eq!(fields.len(), 4, "{line}");
            Allowance {
                file: fields[0],
                span: fields[1],
                count: fields[2].parse().unwrap(),
                reason: fields[3],
            }
        })
        .collect()
}

const ENV_ALLOWANCES: &str = include_str!("fixtures/git_environment_allowlist.tsv");
const CLONE_ALLOWANCES: &str = include_str!("fixtures/git_clone_allowlist.tsv");

fn normalized(toks: &[Token]) -> String {
    toks.iter().map(Token::text).collect()
}

/// The nearest enclosing call, including its callee and its entire argument
/// group. Tuple/array groups are skipped so a setting's value remains bound.
fn call_span(toks: &[Token], index: usize) -> (usize, usize) {
    let mut stack = Vec::new();
    for (at, token) in toks[..index].iter().enumerate() {
        if token.punct('(') || token.punct('[') || token.punct('{') {
            stack.push(at);
        } else if token.punct(')') || token.punct(']') || token.punct('}') {
            stack.pop();
        }
    }
    for open in stack.into_iter().rev() {
        if !toks[open].punct('(') || open == 0 {
            continue;
        }
        let callee = if toks[open - 1].punct('!') && open > 1 {
            open - 2
        } else {
            open - 1
        };
        if matches!(toks[callee], Token::Ident(_)) {
            return (callee, group_end(toks, open));
        }
    }
    (index, index)
}

/// Whether a decoded literal can carry a clone invocation, read as the shell
/// commands it could hold: in one command (text between line ends, `;`,
/// `&`, `|`, backticks or parentheses), whose words are split at blanks and
/// commas and stripped of quotes and brackets, the word `clone` comes first
/// or after an option (`-C`, `--no-pager`) or a word that names git, or a
/// word names the `git-clone` program itself (`git-clone`, a path to it in
/// git's exec path, `git-clone.exe`). An
/// argument vector element (`"clone"`), a shell line (`"git -C dir clone a
/// b"`), an argument list without the program (`"-C dir clone a b"`) and a
/// split command (`"clone --bare a b"`) each match; prose that says "this
/// clone" or quotes `git fetch` beside it does not, so a message is judged
/// as text and never needs an allowance.
fn clone_invocation(value: &str) -> bool {
    value
        .split(['\n', ';', '&', '|', '`', '(', ')'])
        .any(|command| {
            let words: Vec<&str> = command
                .split(|c: char| c.is_whitespace() || c == ',')
                .map(|word| word.trim_matches(|c: char| "\"'[]{}".contains(c)))
                .filter(|word| !word.is_empty())
                .collect();
            let option = |word: &str| {
                word.strip_prefix('-')
                    .and_then(|rest| rest.chars().next())
                    .is_some_and(|c| c == '-' || c.is_ascii_alphanumeric())
            };
            words.iter().enumerate().any(|(at, word)| {
                names_program(word, "git-clone")
                    || (*word == "clone"
                        && (at == 0
                            || words[..at]
                                .iter()
                                .any(|before| option(before) || names_git(before))))
            })
        })
}

fn clone_spans(source: &str) -> Vec<String> {
    let toks = tokens(source);
    let mut spans = std::collections::BTreeSet::new();
    for (index, token) in toks.iter().enumerate() {
        if matches!(token, Token::Str(value) if clone_invocation(value)) {
            spans.insert(call_span(&toks, index));
        }
    }
    spans
        .into_iter()
        .map(|(start, end)| normalized(&toks[start..=end]))
        .collect()
}

fn injected_configuration(value: &str) -> bool {
    value
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .any(|part| {
            !part.is_empty()
                && ([
                    "GIT_CONFIG_COUNT",
                    "GIT_CONFIG_PARAMETERS",
                    "GIT_CONFIG_KEY_",
                    "GIT_CONFIG_VALUE_",
                ]
                .iter()
                .any(|name| name.starts_with(part))
                    || ["GIT_CONFIG_KEY_", "GIT_CONFIG_VALUE_"]
                        .iter()
                        .any(|prefix| {
                            part.strip_prefix(prefix)
                                .is_some_and(|tail| tail.chars().all(|c| c.is_ascii_digit()))
                        }))
        })
}

fn environment_spans(source: &str) -> Vec<String> {
    let toks = tokens(source);
    let mut spans = std::collections::BTreeSet::new();
    for (index, token) in toks.iter().enumerate() {
        let call = toks.get(index + 1).is_some_and(|token| token.punct('('));
        if token.is("env_clear") || (token.is("envs") && call) {
            spans.insert((
                index,
                if call {
                    group_end(&toks, index + 1)
                } else {
                    index
                },
            ));
        } else if (token.is("env") || token.is("env_remove")) && call {
            let end = group_end(&toks, index + 1);
            let args = arguments(&toks[index + 2..end]);
            if args.first().and_then(|arg| literal(arg)).is_none() {
                spans.insert((index, end));
            }
        }
        if matches!(token, Token::Str(value) if injected_configuration(value)) {
            spans.insert(call_span(&toks, index));
        }
    }
    spans
        .into_iter()
        .map(|(start, end)| normalized(&toks[start..=end]))
        .collect()
}

fn unlisted_spans(file: &str, spans: &[String], allowed: &[Allowance<'_>]) -> Vec<String> {
    let mut counts = std::collections::BTreeMap::new();
    for span in spans {
        *counts.entry(span.as_str()).or_insert(0_usize) += 1;
    }
    for entry in allowed.iter().filter(|entry| entry.file == file) {
        counts.entry(entry.span).or_insert(0);
    }
    counts
        .into_iter()
        .filter_map(|(span, count)| {
            let entry = allowed
                .iter()
                .find(|entry| entry.file == file && entry.span == span);
            (!entry.is_some_and(|entry| entry.count == count && !entry.reason.is_empty())).then(
                || {
                    format!(
                        "{file}: {span}: found {count}, allowed {}; AC-4 requires review",
                        entry.map_or(0, |entry| entry.count)
                    )
                },
            )
        })
        .collect()
}

fn scan_rust(spans: fn(&str) -> Vec<String>, table: &str, exclude_helper: bool) -> Vec<String> {
    let (crates, files) = fixture_sources();
    let root = crates.parent().unwrap();
    let allowed = allowances(table);
    let mut seen = std::collections::BTreeSet::new();
    let mut findings = Vec::new();
    for file in files {
        let name = file
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if exclude_helper && name.starts_with("crates/codeflow-fixture/") {
            continue;
        }
        findings.extend(unlisted_spans(
            &name,
            &spans(&std::fs::read_to_string(&file).unwrap()),
            &allowed,
        ));
        seen.insert(name);
    }
    for entry in allowed {
        assert!(
            seen.contains(entry.file),
            "allowance names missing file {}",
            entry.file
        );
    }
    findings
}

#[test]
fn fixture_clones_go_through_the_helper() {
    let findings = scan_rust(clone_spans, CLONE_ALLOWANCES, true);
    assert!(findings.is_empty(), "{}", findings.join("\n"));
}

#[test]
fn fixture_processes_keep_the_inherited_git_configuration() {
    let findings = scan_rust(environment_spans, ENV_ALLOWANCES, false);
    assert!(findings.is_empty(), "{}", findings.join("\n"));
}

#[test]
fn clone_literals_refuse_every_invocation_form() {
    for source in [
        r#"cmd.args(["--no-pager","clone",src,dst]);"#,
        r#"git(dir, &["clone","--no-local","-ql",src,dst]);"#,
        r#"cmd.arg("clone");"#,
        r#"cmd.args(["clone","--no-local",src,dst]).arg("--local");"#,
        r#"cmd.args(["sh", "-c", "git clone x y"]);"#,
        r#"cmd.arg("cl\x6fne");"#,
        r#"cmd.args(["sh", "-c", "cd x && git -C dir clone --depth 2 a b"]);"#,
        r#"cmd.args("clone --bare a b".split(' '));"#,
        r#"cmd.args(["-c", &format!("{git} clone {src} {dst}")]);"#,
        r#"cmd.args(["sh", "-c", "/usr/bin/git --no-pager clone a b"]);"#,
        r#"cmd.args(["sh", "-c", "set -e\ngit clone a b"]);"#,
        r#"let js = "spawnSync(\"git\",[\"clone\",a,b])";"#,
        r#"cmd.args("-C dir clone --depth 2 a b".split(' '));"#,
        r#"Command::new("git-clone").args([src, dst]);"#,
        r#"cmd.args(["sh", "-c", "git-clone src dst"]);"#,
    ] {
        assert!(!clone_spans(source).is_empty(), "{source}");
    }
    assert!(clone_spans("codeflow_fixture::clone(dir, src, dst).run();").is_empty());
    assert!(clone_spans("// git clone x y").is_empty());
}

/// Prose that names a clone is a message, not an invocation: it needs no
/// allowance, whether or not it quotes a git command beside the word.
#[test]
fn clone_prose_is_not_an_invocation() {
    for source in [
        r#"unknown("the reviewed commit is not in this clone");"#,
        r#"format!("this clone's history is shallow at {at}; run `git fetch --unshallow`");"#,
        r#"format!("this clone is shallow at {commit}, so fetch it in full (`git fetch --unshallow`)");"#,
        r#"panic!("a shallow clone proved an answer");"#,
        r#"assert!(ok, "clone: {}", err);"#,
        r#"ok(&out, "task new in a second clone");"#,
        r#"dir.join("managed-clone");"#,
        r#"eprintln!("this repository - a clone of the fixture - is shallow");"#,
    ] {
        assert!(clone_spans(source).is_empty(), "{source}");
    }
}

/// The narrowing keeps a raw clone in code visible: the clone `landing.rs`
/// held before it moved to the helper fails the scan when written back into
/// that file, while the file's own prose about clones still passes.
#[test]
fn a_raw_clone_in_code_still_fails_beside_prose() {
    let file = "crates/codeflow-core/src/workgraph/landing.rs";
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let source = std::fs::read_to_string(root.join(file)).unwrap();
    assert!(source.contains("this clone is shallow"));
    let allowed = allowances(CLONE_ALLOWANCES);
    assert!(unlisted_spans(file, &clone_spans(&source), &allowed).is_empty());
    let raw = format!(
        "{source}\nfn raw() {{ git(dir, &[\"clone\", \"-q\", \"--depth\", \"2\", &url, \"copy\"]); }}"
    );
    let findings = unlisted_spans(file, &clone_spans(&raw), &allowed);
    assert_eq!(
        findings,
        vec![format!(
            "{file}: git(dir,&[\"clone\",\"-q\",\"--depth\",\"2\",&url,\"copy\"]): \
             found 1, allowed 0; AC-4 requires review"
        )]
    );
}

#[test]
fn decoded_environment_tokens_bind_the_whole_call() {
    for source in [
        "cmd.env_clear();",
        "Command::env_clear(&mut cmd);",
        r#"cmd.envs([("GIT_CONFIG_COUNT","0")]);"#,
        r#"let key = "GIT_CONFIG_COUNT"; cmd.env_remove(key);"#,
        r#"cmd.env("GIT_CONFIG_\x43OUNT", "0");"#,
        "cmd.env(\"GIT_CONFIG_COUNT\",\n \"0\");",
        r#"concat!("GIT_CONFIG_", "COUNT");"#,
        "cmd.env(key, value);",
        "cmd.env_remove(key);",
    ] {
        assert!(!environment_spans(source).is_empty(), "{source}");
    }
    assert!(environment_spans(r#"cmd.env("GIT_CONFIG_GLOBAL", "/dev/null");"#).is_empty());
    assert!(environment_spans("// GIT_CONFIG_COUNT env_clear").is_empty());
    assert_eq!(
        environment_spans("cmd.env(\"GIT_CONFIG_COUNT\",\n \"0\");"),
        vec![r#"env("GIT_CONFIG_COUNT","0")"#.to_owned()]
    );
}

#[test]
fn environment_allowances_bind_values_and_duplicate_counts() {
    let file = "crates/codeflow-cli/tests/ci_pin_platforms.rs";
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let source = std::fs::read_to_string(root.join(file)).unwrap();
    let original = environment_spans(&source);
    let allowed = allowances(ENV_ALLOWANCES);
    assert!(unlisted_spans(file, &original, &allowed).is_empty());
    let changed = source.replace("std::env::var(\"GIT_CONFIG_COUNT\").unwrap()", "\"0\"");
    assert_ne!(changed, source);
    let findings = unlisted_spans(file, &environment_spans(&changed), &allowed);
    assert!(findings
        .iter()
        .any(|finding| finding.contains(file) && finding.contains("env(")));
    let duplicate = format!("{source}\nfn duplicate_site() {{ cmd.{}; }}", original[0]);
    let findings = unlisted_spans(file, &environment_spans(&duplicate), &allowed);
    assert!(findings.iter().any(|finding| {
        finding.contains(file)
            && finding.contains(&original[0])
            && finding.contains("found 2, allowed 1")
    }));
    assert!(unlisted_spans(file, &environment_spans(&format!("\n{source}")), &allowed).is_empty());
}

fn scope_clone(source: &str) -> bool {
    let words: Vec<_> = source
        .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
        .filter(|word| !word.is_empty())
        .collect();
    // Conservative vocabulary check: options or bindings between these words
    // cannot hide a newly introduced fixture operation.
    words.contains(&"git") && words.contains(&"clone")
}

fn non_rust_sources(dir: &Path, files: &mut Vec<PathBuf>) {
    if !dir.is_dir() {
        return;
    }
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            // The live-host registry prototype clones a remote URL, outside the suite.
            if path.file_name().is_some_and(|name| name == "proofs") && dir.ends_with("scripts") {
                continue;
            }
            non_rust_sources(&path, files);
        } else if path.extension().is_some_and(|ext| {
            [
                "mjs", "cjs", "js", "ts", "mts", "cts", "jsx", "tsx", "py", "sh", "bash", "zsh",
            ]
            .iter()
            .any(|name| ext == *name)
        })
            // Detects clone in workflow text; never runs git.
            && path
                != Path::new(env!("CARGO_MANIFEST_DIR"))
                    .parent()
                    .unwrap()
                    .parent()
                    .unwrap()
                    .join("scripts/test_workflow_refs.py")
        {
            files.push(path);
        }
    }
}

#[test]
fn non_rust_fixtures_never_clone() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let mut files = Vec::new();
    for area in ["docs-portal/tests", "scripts", "tests"] {
        non_rust_sources(&root.join(area), &mut files);
    }
    let findings: Vec<_> = files
        .into_iter()
        .filter(|file| scope_clone(&std::fs::read_to_string(file).unwrap()))
        .map(|file| {
            format!(
                "{}: AC-4 forbids non-Rust fixture git clone",
                file.display()
            )
        })
        .collect();
    assert!(findings.is_empty(), "{}", findings.join("\n"));
}

#[test]
fn scope_check_refuses_node_and_shell_clones() {
    assert!(scope_clone(r#"spawnSync("git", ["clone", source, dest]);"#));
    assert!(scope_clone("git clone source dest"));
    assert!(scope_clone(
        r#"spawnSync("git", ["--no-pager", "clone", source, dest]);"#
    ));
    assert!(!scope_clone(r#"spawnSync("git", ["status"]);"#));
}

#[test]
fn the_scan_refuses_each_git_spawn_its_subset_can_hide() {
    let refused = [
        r#"let c = Command::new("git");"#,
        "let c = std::process::Command\n    ::new(\n        \"git\"\n    );",
        r#"let c = Command::new("/usr/bin/git");"#,
        r#"let c = Command::new("git.exe");"#,
        // A git-* program is git's own command (`git-clone` in git's exec
        // path) or a helper git dispatches, so it is a git process too.
        r#"let c = Command::new("git-clone");"#,
        r#"let c = Command::new("/usr/libexec/git-core/git-upload-pack");"#,
        r#"let c = Command::new("GIT-RECEIVE-PACK.EXE");"#,
        r#"let c = Command::new(r"C:\Program Files\Git\cmd\git.exe");"#,
        "let c = Command::new(r#\"GIT\"#);",
        "const GIT: &str = \"git\"; let c = Command::new(GIT);",
        "let program = pick(); let c = Command::new(program);",
        "let c = match Command::new(program) {};",
        "use std::process::Command as Spawn;",
        // Round 2 (Codex F8): comments between tokens, escaped literals,
        // an alias, a qualified type, a macro and the constructor as a
        // value.
        "fn make() -> std::process::Command { std::process::Command /* spawn */ ::new(\"git\") }",
        r#"fn make() -> std::process::Command { std::process::Command::new("\x67it") }"#,
        r#"fn make() -> std::process::Command { std::process::Command::new("\u{67}it") }"#,
        "use std::process::Command /* builder */ as Spawn; fn make() -> Spawn { Spawn::new(\"git\") }",
        "type Spawn = std::process::Command; fn make() -> Spawn { Spawn::new(\"git\") }",
        r#"fn make() -> std::process::Command { <std::process::Command>::new("git") }"#,
        "macro_rules! launch { ($c:ident, $p:expr) => { $c::new($p) }; } \
         fn make() -> Command { launch!(Command, \"git\") }",
        r#"let make = Command::new; let c = make("git");"#,
        "let c = Command::new(\"gi\\\n    t\");",
        // Round 3 (Codex F8): escapes and spellings Rust accepts inside the
        // subset, each compiled by Codex to a Command whose program is git.
        "fn make() -> std::process::Command { std::process::Command::new(\"\\u{0_067}it\") }",
        "fn make() -> std::process::Command { std::process::Command::new(\"\\u{6_7}\\u{6_9}\\u{7_4}\") }",
        "fn make() -> std::process::Command { std::process::Command::new(\"gi\\\r\n    t\") }",
        "fn make() -> std::process::Command { std::process::Command::r#new(\"git\") }",
        "fn make() -> std::process::Command { <std::process::Command>::r#new(\"git\") }",
        "type Spawn = (std::process::Command); fn make() -> Spawn { Spawn::new(\"git\") }",
        "macro_rules! launch { ($c:ty, $p:expr) => { <$c>::new($p) }; } \
         fn make() -> std::process::Command { launch!(std::process::Command, \"git\") }",
        "fn make() -> r#Command { r#Command::new(\"git\") }",
        "fn make() -> Command { Command::<>::new(\"git\") }",
        // A literal the scan cannot decode is refused, not read as another
        // program.
        r#"let c = Command::new("\q");"#,
        r#"let c = Command::new("\u{d800}");"#,
        r#"let c = Command::new("\u{_67}it");"#,
    ];
    for source in refused {
        assert!(
            !violations("probe.rs", source).is_empty(),
            "the scan missed: {source}"
        );
    }
    let passed = [
        r#"let c = Command::new("gh");"#,
        r#"let c = Command::new("gitleaks");"#,
        r#"let c = Command::new("github");"#,
        r#"let c = Command::new("my-git-tool");"#,
        r#"// Command::new("git")"#,
        r#"/* Command::new("git") */"#,
        r#"let s = "Command::new(\"git\")";"#,
        r#"let s = r"Command::new(program)";"#,
        r#"let c = MyCommand::new("git");"#,
        r#"let c = match Command::new("sh").status() {};"#,
        "let q = '\"'; let c = Command::new(\"sh\");",
        r#"let c = Command::new("gh") /* not git */;"#,
        "use std::process::{Command, Stdio}; fn f(c: &mut Command) -> Option<Command> { None }",
        "type Modes = BTreeMap<String, ModeCommand>;",
        r#"let s = "type X = Command; Command::new(\"git\")";"#,
        r#"let c = Command::new("my tool");"#,
        r#"let c = Command::new("\u{6_7}h");"#,
        "let c = Command::new(\"g\\\r\n    h\");",
        "type Pair = (Command, Command);",
        "fn f(c: &mut r#Command) {}",
    ];
    for source in passed {
        assert!(
            violations("probe.rs", source).is_empty(),
            "the scan refused: {source}: {:?}",
            violations("probe.rs", source)
        );
    }
}

/// Whether a `cfg` predicate holds only in a test build: `test`, an
/// `all(...)` with one such part, or an `any(...)` whose every part is one.
/// `not(...)` and any other predicate can hold in a production build.
fn requires_test(predicate: &[Token]) -> bool {
    match predicate {
        [word] => word.is("test"),
        [head, open, ..] if open.punct('(') && (head.is("all") || head.is("any")) => {
            let end = group_end(predicate, 1);
            if end + 1 != predicate.len() {
                return false;
            }
            let mut parts = Vec::new();
            let mut start = 2;
            let mut index = 2;
            while index < end {
                if predicate[index].punct('(') || predicate[index].punct('[') {
                    index = group_end(predicate, index);
                } else if predicate[index].punct(',') {
                    parts.push(&predicate[start..index]);
                    start = index + 1;
                }
                index += 1;
            }
            parts.push(&predicate[start..end]);
            parts.retain(|part| !part.is_empty());
            if head.is("all") {
                parts.iter().any(|part| requires_test(part))
            } else {
                !parts.is_empty() && parts.iter().all(|part| requires_test(part))
            }
        }
        _ => false,
    }
}

/// Each `.output()`, `.status()` or `.spawn()` call in production code, as
/// `<enclosing fn> .<method>()`. Items under a `cfg` that holds only in a
/// test build ([`requires_test`]) are skipped. A git2 `delta.status()` reads the same as a
/// process call here, so the table lists those too, with that reason.
fn bare_spawn_spans(source: &str) -> Vec<String> {
    let toks = tokens(source);
    let mut spans = Vec::new();
    let mut function = String::from("<file>");
    let mut index = 0;
    while index < toks.len() {
        if toks[index].punct('#') && toks.get(index + 1).is_some_and(|t| t.punct('[')) {
            let end = group_end(&toks, index + 1);
            let attribute = &toks[index + 2..end];
            let testing = attribute.len() > 3
                && attribute[0].is("cfg")
                && attribute[1].punct('(')
                && requires_test(&attribute[2..attribute.len() - 1]);
            index = end + 1;
            if testing {
                // Skip the item: to its `;` or past its body.
                while index < toks.len() && !toks[index].punct(';') && !toks[index].punct('{') {
                    if toks[index].punct('(') || toks[index].punct('[') {
                        index = group_end(&toks, index);
                    }
                    index += 1;
                }
                if index < toks.len() && toks[index].punct('{') {
                    index = group_end(&toks, index);
                }
                index += 1;
            }
            continue;
        }
        if toks[index].is("fn") {
            if let Some(Token::Ident(name)) = toks.get(index + 1) {
                function.clone_from(name);
            }
        }
        if toks[index].punct('.') {
            if let Some(Token::Ident(method)) = toks.get(index + 1) {
                if matches!(method.as_str(), "output" | "status" | "spawn")
                    && toks.get(index + 2).is_some_and(|t| t.punct('('))
                    && toks.get(index + 3).is_some_and(|t| t.punct(')'))
                {
                    spans.push(format!("{function} .{method}()"));
                }
            }
        }
        index += 1;
    }
    spans
}

const UNOWNED_SPAWNS: &str = include_str!("fixtures/unowned_spawn_allowlist.tsv");

/// TSK-327: every process the production crates start outside the owned
/// and bounded helpers is listed with who ends it. A process on a hook,
/// guard, CI or doctor path either runs through an owned group
/// (`git::owned`, `remote_query`, `git_config::bounded_output`) or names
/// its row of the PR 699 spawn table; any other names why it is off those
/// paths. A new bare `.output()`, `.status()` or `.spawn()` fails here
/// until it is routed through a helper or listed with its reason.
#[test]
fn every_bare_spawn_is_listed_with_its_owner() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let root = crates.parent().unwrap();
    let allowed = allowances(UNOWNED_SPAWNS);
    let mut files = Vec::new();
    for krate in ["codeflow-core", "codeflow-cli"] {
        rust_files(&crates.join(krate).join("src"), &mut files);
    }
    let mut findings = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for file in files {
        let name = file
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let stem = file.file_stem().unwrap().to_string_lossy();
        // Test-only sources, included under `#[cfg(test)]`.
        if stem == "tests" || stem.ends_with("_tests") {
            continue;
        }
        let spans = bare_spawn_spans(&std::fs::read_to_string(&file).unwrap());
        findings.extend(unlisted_spans(&name, &spans, &allowed));
        seen.insert(name);
    }
    for entry in &allowed {
        assert!(
            seen.contains(entry.file),
            "the unowned spawn table names missing file {}",
            entry.file
        );
    }
    assert!(findings.is_empty(), "{}", findings.join("\n"));
}

#[test]
fn the_bare_spawn_scan_reads_calls_and_skips_test_items() {
    let source = "fn run(c: &mut Command) { c.output(); c.status().unwrap(); }\n\
                  fn later() { x.spawn ( ); y.output_with(1); z.status; }\n\
                  #[cfg(test)] mod tests { fn t() { c.output(); } }\n\
                  #[cfg(all(test, unix))] fn helper() { c.spawn(); }\n\
                  #[cfg(not(test))] fn real() { c.output(); }\n\
                  #[cfg(any(test, unix))] fn either() { c.status(); }\n\
                  #[cfg(all(unix, any(test, windows)))] fn mixed() { c.spawn(); }\n\
                  #[cfg(any(test, all(test, unix)))] fn tested() { c.spawn(); }\n\
                  #[cfg(all(not(test), unix))] fn built() { c.output(); }";
    assert_eq!(
        bare_spawn_spans(source),
        [
            "run .output()",
            "run .status()",
            "later .spawn()",
            "real .output()",
            "either .status()",
            "mixed .spawn()",
            "built .output()"
        ]
    );
}
