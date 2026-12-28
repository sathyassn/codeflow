//! Closed-world certification for narrow read-only Git inspection and
//! exit-status checks under `security.text_guard` (`strict` mode).
//!
//! The strict text rule refuses any command line that contains a run-time
//! expansion once the line's working directory cannot be established by the
//! modeled launcher/interpreter grammar (TSK-397). That rule protects against
//! directory-derived paths and hidden execution, but it also rejects two
//! narrow, side-effect-free inspection idioms:
//!
//! 1. A `for <var> in <literal-hex-SHAs>; do ... done` loop whose body runs
//!    only certified read-only Git inspection commands (such as
//!    `git merge-base --is-ancestor $c HEAD`) and optional literal/status
//!    `echo`, optionally combined with other certified read-only Git
//!    inspection commands (such as `git diff --stat ... -- .github/workflows/`).
//! 2. Certified read-only inspection/check commands followed by bare `echo $?`
//!    (or `echo "$?"` / `echo "rc=$?"`), where `$?` can only expand to a
//!    decimal exit status `0..=255` and the line has no redirections,
//!    interpreters, shells, directory changes, assignments, or other
//!    run-time expansions.
//!
//! Like [`super::prose`], this module parses the raw command text directly
//! with its own small, fail-closed grammar instead of trusting stripped shell
//! tokens. Any syntax, option, command, or expansion outside this grammar
//! returns `false`, leaving the existing strict `security.text_guard` refusal
//! untouched. All other guards (`git_guard`, `startup`, `secret_reads`,
//! `runner_violations`, `dangerous`, `privilege`, `saved_state`, etc.) still
//! run unchanged on every certified line.

/// Maximum number of literal SHAs in a certified `for` loop, matching
/// `composed::paths`'s 64-state resolution bound so downstream checks still
/// expand every iteration literally.
const MAX_FOR_SHAS: usize = 64;

/// Maximum `for` loop nesting depth allowed by the certifier.
const MAX_FOR_DEPTH: usize = 2;

/// Global `git` flags that take no value and neither change directory,
/// alter Git configuration, nor execute helpers.
const SAFE_GIT_GLOBALS: &[&str] = &[
    "--no-pager",
    "-P",
    "--no-optional-locks",
    "--no-replace-objects",
    "--no-advice",
    "--no-lazy-fetch",
];

/// Git builtin subcommands that perform only read-only repository/history
/// inspection (with dangerous options like `--output`, `--ext-diff`,
/// `--textconv`, `--no-index`, `-O`, `--stdin`, `--batch*` still rejected).
const READONLY_GIT_SUBCOMMANDS: &[&str] = &[
    "merge-base",
    "diff",
    "status",
    "log",
    "show",
    "rev-parse",
    "rev-list",
    "show-ref",
    "for-each-ref",
    "ls-files",
    "ls-tree",
    "cat-file",
    "check-ignore",
    "check-attr",
];

/// Plain read-only check utilities permitted alongside `; echo $?` when given
/// strictly literal (zero-expansion) arguments and zero redirections.
/// Deliberately excludes utilities with file-writing or command-executing
/// flags (`sort -o`/`--compress-program`, `uniq in out`, `sed`, `awk`,
/// `find`, `xargs`, `tee`, shells, interpreters, and directory builtins).
const READONLY_CHECK_PROGRAMS: &[&str] = &[
    "true",
    "false",
    ":",
    "pwd",
    "ls",
    "cat",
    "head",
    "tail",
    "wc",
    "cut",
    "tr",
    "diff",
    "cmp",
    "stat",
    "readlink",
    "basename",
    "dirname",
    "which",
    "shasum",
    "sha256sum",
    "md5",
    "md5sum",
    "cksum",
    "grep",
    "egrep",
    "fgrep",
];

/// Loop variable names rejected so a `for` loop never shadows shell, path,
/// hook, or Git environment state.
const FORBIDDEN_LOOP_VARS: &[&str] = &[
    "PATH",
    "HOME",
    "PWD",
    "OLDPWD",
    "CDPATH",
    "cdpath",
    "IFS",
    "ENV",
    "BASH_ENV",
    "ZDOTDIR",
    "PROMPT_COMMAND",
    "XDG_CONFIG_HOME",
    "SHELL",
    "TMPDIR",
    "LD_PRELOAD",
    "LD_LIBRARY_PATH",
    "DYLD_INSERT_LIBRARIES",
];

/// Reserved shell words that are never accepted as a simple command program.
const RESERVED_WORDS: &[&str] = &[
    "if", "then", "else", "elif", "fi", "while", "until", "case", "esac", "select", "function",
    "time", "coproc", "for", "do", "done", "in",
];

/// Return `true` only when the raw command line `raw` is strictly within the
/// closed-world read-only Git inspection / exit-status check grammar.
pub(crate) fn certifies(raw: &str) -> bool {
    parse_certified(raw, false)
}

/// Return `true` only when `raw` is within the closed-world read-only grammar
/// (allowing standalone `echo` or safe `printf` of `$?` / `${?}`), contains
/// at least one real `$?` / `${?}` exit-status expansion, and every spelling
/// of `$?` or `${?}` on the line is such a real expansion.
pub(crate) fn certifies_exit_status(raw: &str) -> bool {
    parse_certified(raw, true)
}

fn parse_certified(raw: &str, exit_status_only: bool) -> bool {
    if raw.is_empty() || !raw.chars().all(char_allowed) {
        return false;
    }
    let Some(items) = tokenize(raw, exit_status_only) else {
        return false;
    };
    if items.is_empty() {
        return false;
    }
    if exit_status_only {
        let real: usize = items
            .iter()
            .filter_map(|item| match item {
                Item::Word(word) => Some(
                    word.atoms
                        .iter()
                        .filter(|atom| matches!(atom, Atom::ExitStatus))
                        .count(),
                ),
                Item::Sep(_) => None,
            })
            .sum();
        let spelled = raw.matches("$?").count() + raw.matches("${?}").count();
        if real == 0 || real != spelled {
            return false;
        }
    }
    let mut parser = Parser {
        items: &items,
        at: 0,
        active_for_vars: Vec::new(),
        exit_status_only,
    };
    parser.parse_list(false, false) && parser.at == items.len()
}

fn char_allowed(c: char) -> bool {
    matches!(c, '\n' | '\t' | ' '..='~')
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sep {
    Semi,
    And,
    Or,
    Pipe,
    Newline,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Atom {
    Bare(String),
    Single(String),
    DoubleLiteral(String),
    Var(String),
    ExitStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Word {
    atoms: Vec<Atom>,
    quoted: bool,
}

impl Word {
    fn bare_str(&self) -> Option<&str> {
        if self.quoted {
            return None;
        }
        match self.atoms.as_slice() {
            [Atom::Bare(s)] => Some(s.as_str()),
            _ => None,
        }
    }

    fn is_bare_exact(&self, expected: &str) -> bool {
        self.bare_str() == Some(expected)
    }

    fn has_expansions(&self) -> bool {
        self.atoms
            .iter()
            .any(|atom| matches!(atom, Atom::Var(_) | Atom::ExitStatus))
    }

    fn has_exit_status(&self) -> bool {
        self.atoms
            .iter()
            .any(|atom| matches!(atom, Atom::ExitStatus))
    }

    fn literal_text(&self) -> Option<String> {
        if self.has_expansions() {
            return None;
        }
        let mut out = String::new();
        for atom in &self.atoms {
            match atom {
                Atom::Bare(s) | Atom::Single(s) | Atom::DoubleLiteral(s) => out.push_str(s),
                Atom::Var(_) | Atom::ExitStatus => return None,
            }
        }
        Some(out)
    }

    fn starts_with_dash(&self) -> bool {
        match self.atoms.first() {
            Some(Atom::Bare(s) | Atom::Single(s) | Atom::DoubleLiteral(s)) => s.starts_with('-'),
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Item {
    Sep(Sep),
    Word(Word),
}

fn is_ws(c: char) -> bool {
    c == ' ' || c == '\t'
}

fn is_delimiter(c: Option<char>) -> bool {
    matches!(c, None | Some(' ' | '\t' | '\n' | ';' | '&' | '|'))
}

fn bare_char(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || matches!(
            c,
            '_' | '.' | '/' | ':' | ',' | '%' | '=' | '+' | '@' | '-' | '~'
        )
}

fn tokenize(raw: &str, allow_braced_status: bool) -> Option<Vec<Item>> {
    let chars: Vec<char> = raw.chars().collect();
    let mut at = 0;
    let mut items = Vec::new();

    while at < chars.len() {
        let c = chars[at];
        if is_ws(c) {
            at += 1;
            continue;
        }
        match c {
            '\n' => {
                at += 1;
                items.push(Item::Sep(Sep::Newline));
            }
            ';' => {
                at += 1;
                if matches!(chars.get(at), Some(';' | '&' | '|')) {
                    return None;
                }
                items.push(Item::Sep(Sep::Semi));
            }
            '&' => {
                if chars.get(at + 1) != Some(&'&') {
                    return None;
                }
                at += 2;
                if matches!(chars.get(at), Some('&' | '|' | ';')) {
                    return None;
                }
                items.push(Item::Sep(Sep::And));
            }
            '|' => {
                if chars.get(at + 1) == Some(&'|') {
                    at += 2;
                    if matches!(chars.get(at), Some('&' | '|' | ';')) {
                        return None;
                    }
                    items.push(Item::Sep(Sep::Or));
                } else {
                    at += 1;
                    if matches!(chars.get(at), Some('&' | ';')) {
                        return None;
                    }
                    items.push(Item::Sep(Sep::Pipe));
                }
            }
            '[' | ']' => {
                // Allow `[` and `]` strictly as standalone test-command tokens,
                // never inside globs (`a[0]`, `[a]`) or `[[ ... ]]`.
                if !is_delimiter(chars.get(at + 1).copied()) {
                    return None;
                }
                at += 1;
                items.push(Item::Word(Word {
                    atoms: vec![Atom::Bare(c.to_string())],
                    quoted: false,
                }));
            }
            '<' | '>' | '(' | ')' | '{' | '}' | '\\' | '`' | '#' | '!' | '*' | '?' | '^' => {
                return None;
            }
            _ => {
                let word = parse_word(&chars, &mut at, allow_braced_status)?;
                items.push(Item::Word(word));
            }
        }
    }

    Some(items)
}

fn parse_word(chars: &[char], at: &mut usize, allow_braced_status: bool) -> Option<Word> {
    let mut atoms = Vec::new();
    let mut quoted = false;
    let mut last_char: Option<char> = None;

    while *at < chars.len() {
        let c = chars[*at];
        if is_ws(c) || matches!(c, '\n' | ';' | '&' | '|') {
            break;
        }
        match c {
            '\'' => {
                quoted = true;
                *at += 1;
                let start = *at;
                while *at < chars.len() && chars[*at] != '\'' {
                    *at += 1;
                }
                if *at >= chars.len() {
                    return None;
                }
                let text: String = chars[start..*at].iter().collect();
                last_char = text.chars().last().or(last_char);
                *at += 1;
                atoms.push(Atom::Single(text));
            }
            '"' => {
                quoted = true;
                *at += 1;
                let mut buf = String::new();
                let mut closed = false;
                while *at < chars.len() {
                    let ch = chars[*at];
                    match ch {
                        '"' => {
                            *at += 1;
                            closed = true;
                            break;
                        }
                        '\\' | '`' => return None,
                        '$' => {
                            if !buf.is_empty() {
                                atoms.push(Atom::DoubleLiteral(std::mem::take(&mut buf)));
                            }
                            atoms.push(parse_dollar(chars, at, allow_braced_status)?);
                            last_char = None;
                        }
                        other => {
                            buf.push(other);
                            *at += 1;
                        }
                    }
                }
                if !closed {
                    return None;
                }
                if !buf.is_empty() || atoms.is_empty() {
                    last_char = buf.chars().last().or(last_char);
                    atoms.push(Atom::DoubleLiteral(buf));
                }
            }
            '$' => {
                atoms.push(parse_dollar(chars, at, allow_braced_status)?);
                last_char = None;
            }
            other if bare_char(other) => {
                let mut buf = String::new();
                while *at < chars.len() {
                    let ch = chars[*at];
                    if is_ws(ch) || matches!(ch, '\n' | ';' | '&' | '|' | '\'' | '"' | '$') {
                        break;
                    }
                    if !bare_char(ch) {
                        return None;
                    }
                    // Reject every unquoted tilde that a shell may expand
                    // (word start, or after `=` or `:`). Keep mid-word git
                    // revision tildes such as `HEAD~1`.
                    if ch == '~'
                        && (atoms.is_empty() && buf.is_empty()
                            || matches!(buf.chars().last().or(last_char), None | Some('=' | ':')))
                    {
                        return None;
                    }
                    buf.push(ch);
                    *at += 1;
                }
                last_char = buf.chars().last().or(last_char);
                atoms.push(Atom::Bare(buf));
            }
            _ => return None,
        }
    }

    (!atoms.is_empty()).then_some(Word { atoms, quoted })
}

/// Parse `$?`, `$IDENT`, or `${IDENT}` directly from raw characters.
/// Rejects `$(...)`, `$((...))`, `$'...'`, `$"..."`, `${...}` with any
/// operator/subscript, positional/other special parameters, and bare `$`.
fn parse_dollar(chars: &[char], at: &mut usize, allow_braced_status: bool) -> Option<Atom> {
    if chars.get(*at) != Some(&'$') {
        return None;
    }
    *at += 1;
    match chars.get(*at).copied()? {
        '?' => {
            *at += 1;
            Some(Atom::ExitStatus)
        }
        '{' => {
            *at += 1;
            if allow_braced_status
                && chars.get(*at) == Some(&'?')
                && chars.get(*at + 1) == Some(&'}')
            {
                *at += 2;
                return Some(Atom::ExitStatus);
            }
            let name = parse_ident(chars, at)?;
            if chars.get(*at) != Some(&'}') {
                return None;
            }
            *at += 1;
            Some(Atom::Var(name))
        }
        c if c.is_ascii_alphabetic() || c == '_' => {
            let name = parse_ident(chars, at)?;
            Some(Atom::Var(name))
        }
        _ => None,
    }
}

fn parse_ident(chars: &[char], at: &mut usize) -> Option<String> {
    let first = chars.get(*at).copied()?;
    if !(first.is_ascii_alphabetic() || first == '_') {
        return None;
    }
    let start = *at;
    *at += 1;
    while *at < chars.len() && (chars[*at].is_ascii_alphanumeric() || chars[*at] == '_') {
        *at += 1;
    }
    Some(chars[start..*at].iter().collect())
}

struct Parser<'a> {
    items: &'a [Item],
    at: usize,
    active_for_vars: Vec<String>,
    exit_status_only: bool,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&'a Item> {
        self.items.get(self.at)
    }

    fn skip_newlines(&mut self) {
        while matches!(self.peek(), Some(Item::Sep(Sep::Newline))) {
            self.at += 1;
        }
    }

    fn peek_bare(&self, expected: &str) -> bool {
        matches!(self.peek(), Some(Item::Word(word)) if word.is_bare_exact(expected))
    }

    fn remaining_is_list_end(&self) -> bool {
        self.items[self.at..]
            .iter()
            .all(|item| matches!(item, Item::Sep(Sep::Newline)))
    }

    fn parse_list(&mut self, stop_at_done: bool, in_for_body: bool) -> bool {
        self.skip_newlines();
        let mut count = 0usize;
        let mut prev_sep: Option<Sep> = None;

        loop {
            if self.at >= self.items.len() {
                return !stop_at_done && count > 0 && prev_sep != Some(Sep::Pipe);
            }
            if stop_at_done && self.peek_bare("done") {
                return count > 0 && prev_sep != Some(Sep::Pipe);
            }

            let parsed_for = if self.peek_bare("for") {
                if prev_sep == Some(Sep::Pipe) || self.active_for_vars.len() >= MAX_FOR_DEPTH {
                    return false;
                }
                if !self.parse_for_loop() {
                    return false;
                }
                true
            } else {
                let start = self.at;
                while matches!(self.peek(), Some(Item::Word(_))) {
                    self.at += 1;
                }
                if self.at == start {
                    return false;
                }
                let words: Vec<&Word> = self.items[start..self.at]
                    .iter()
                    .filter_map(|item| match item {
                        Item::Word(word) => Some(word),
                        Item::Sep(_) => None,
                    })
                    .collect();
                let next_is_pipe = matches!(self.peek(), Some(Item::Sep(Sep::Pipe)));
                let in_pipeline = prev_sep == Some(Sep::Pipe) || next_is_pipe;
                let at_final_command = !stop_at_done && self.remaining_is_list_end();
                if !self.validate_simple_command(
                    &words,
                    in_for_body,
                    in_pipeline,
                    prev_sep,
                    at_final_command,
                ) {
                    return false;
                }
                false
            };
            count += 1;

            match self.peek() {
                None => return !stop_at_done,
                Some(Item::Sep(sep @ (Sep::Semi | Sep::Newline))) => {
                    let sep = *sep;
                    self.at += 1;
                    self.skip_newlines();
                    prev_sep = Some(sep);
                    if self.at >= self.items.len() {
                        return !stop_at_done;
                    }
                    if stop_at_done && self.peek_bare("done") {
                        return true;
                    }
                }
                Some(Item::Sep(sep @ (Sep::And | Sep::Or))) => {
                    let sep = *sep;
                    self.at += 1;
                    self.skip_newlines();
                    prev_sep = Some(sep);
                    if self.at >= self.items.len() || (stop_at_done && self.peek_bare("done")) {
                        return false;
                    }
                }
                Some(Item::Sep(Sep::Pipe)) => {
                    if parsed_for {
                        return false;
                    }
                    self.at += 1;
                    self.skip_newlines();
                    prev_sep = Some(Sep::Pipe);
                    if self.at >= self.items.len()
                        || (stop_at_done && self.peek_bare("done"))
                        || self.peek_bare("for")
                    {
                        return false;
                    }
                }
                Some(Item::Word(_)) => return false,
            }
        }
    }

    fn parse_for_loop(&mut self) -> bool {
        if !self.peek_bare("for") {
            return false;
        }
        self.at += 1;

        let Some(Item::Word(var_word)) = self.peek() else {
            return false;
        };
        let Some(var) = var_word.bare_str() else {
            return false;
        };
        if !valid_for_var(var) || self.active_for_vars.iter().any(|existing| existing == var) {
            return false;
        }
        let var = var.to_string();
        self.at += 1;

        if !self.peek_bare("in") {
            return false;
        }
        self.at += 1;

        let mut sha_count = 0usize;
        while let Some(Item::Word(word)) = self.peek() {
            let Some(text) = word.literal_text() else {
                return false;
            };
            if !is_hex_sha(&text) {
                return false;
            }
            sha_count += 1;
            if sha_count > MAX_FOR_SHAS {
                return false;
            }
            self.at += 1;
        }
        if sha_count == 0 {
            return false;
        }

        if !matches!(self.peek(), Some(Item::Sep(Sep::Semi | Sep::Newline))) {
            return false;
        }
        self.at += 1;
        self.skip_newlines();

        if !self.peek_bare("do") {
            return false;
        }
        self.at += 1;
        self.skip_newlines();

        self.active_for_vars.push(var);
        let body_ok = self.parse_list(true, true);
        self.active_for_vars.pop();
        if !body_ok || !self.peek_bare("done") {
            return false;
        }
        self.at += 1;
        true
    }

    fn validate_simple_command(
        &self,
        words: &[&Word],
        in_for_body: bool,
        in_pipeline: bool,
        prev_sep: Option<Sep>,
        at_final_command: bool,
    ) -> bool {
        let Some(program) = words.first().and_then(|word| word.bare_str()) else {
            return false;
        };
        if program.contains('=')
            || program.starts_with('/')
            || program.starts_with('.')
            || program.starts_with('-')
            || RESERVED_WORDS.contains(&program)
        {
            return false;
        }
        let args = &words[1..];
        match program {
            "git" => self.validate_git(args),
            "echo" => {
                self.validate_echo(args, in_for_body, in_pipeline, prev_sep, at_final_command)
            }
            "printf" if self.exit_status_only => {
                self.validate_printf(args, in_for_body, in_pipeline, prev_sep, at_final_command)
            }
            other if !in_for_body => validate_readonly_check(other, args),
            _ => false,
        }
    }

    fn validate_git(&self, args: &[&Word]) -> bool {
        let mut idx = 0usize;
        while let Some(word) = args.get(idx) {
            if let Some(flag) = word.bare_str() {
                if SAFE_GIT_GLOBALS.contains(&flag) {
                    idx += 1;
                    continue;
                }
            }
            break;
        }
        let Some(sub) = args.get(idx).and_then(|word| word.bare_str()) else {
            return false;
        };
        if !READONLY_GIT_SUBCOMMANDS.contains(&sub) {
            return false;
        }
        let mut after_double_dash = false;
        for arg in &args[idx + 1..] {
            if arg.is_bare_exact("--") {
                after_double_dash = true;
                continue;
            }
            if arg.has_exit_status() {
                return false;
            }
            if let Some(text) = arg.literal_text() {
                if !after_double_dash && forbidden_git_option(sub, &text) {
                    return false;
                }
                continue;
            }
            if after_double_dash || !valid_git_loop_var_arg(arg, &self.active_for_vars) {
                return false;
            }
        }
        true
    }

    fn validate_echo(
        &self,
        args: &[&Word],
        in_for_body: bool,
        in_pipeline: bool,
        prev_sep: Option<Sep>,
        at_final_command: bool,
    ) -> bool {
        let any_exit_status = args.iter().any(|word| word.has_exit_status());
        if in_pipeline && any_exit_status {
            return false;
        }
        let sep_ok = prev_sep == Some(Sep::Semi) || (self.exit_status_only && prev_sep.is_none());
        if !in_for_body && any_exit_status && (!at_final_command || !sep_ok) {
            return false;
        }
        if args.first().is_some_and(|word| word.starts_with_dash()) {
            return false;
        }
        for arg in args {
            let has_exit = arg.has_exit_status();
            for atom in &arg.atoms {
                match atom {
                    Atom::Var(name) => {
                        if !self.active_for_vars.iter().any(|active| active == name) {
                            return false;
                        }
                    }
                    Atom::ExitStatus => {}
                    Atom::Bare(s) | Atom::Single(s) | Atom::DoubleLiteral(s) => {
                        if has_exit && (s.contains('/') || s.contains('\\')) {
                            return false;
                        }
                    }
                }
            }
        }
        true
    }

    fn validate_printf(
        &self,
        args: &[&Word],
        in_for_body: bool,
        in_pipeline: bool,
        prev_sep: Option<Sep>,
        at_final_command: bool,
    ) -> bool {
        let Some((format, rest)) = args.split_first() else {
            return false;
        };
        let Some(format_text) = format.literal_text() else {
            return false;
        };
        if format_text.starts_with('-') || !safe_printf_format(&format_text) {
            return false;
        }
        let any_exit_status = rest.iter().any(|word| word.has_exit_status());
        if in_pipeline && any_exit_status {
            return false;
        }
        let sep_ok = prev_sep == Some(Sep::Semi) || (self.exit_status_only && prev_sep.is_none());
        if !in_for_body && any_exit_status && (!at_final_command || !sep_ok) {
            return false;
        }
        for arg in rest {
            let has_exit = arg.has_exit_status();
            for atom in &arg.atoms {
                match atom {
                    Atom::Var(name) => {
                        if !self.active_for_vars.iter().any(|active| active == name) {
                            return false;
                        }
                    }
                    Atom::ExitStatus => {}
                    Atom::Bare(s) | Atom::Single(s) | Atom::DoubleLiteral(s) => {
                        if has_exit && (s.contains('/') || s.contains('\\')) {
                            return false;
                        }
                    }
                }
            }
        }
        true
    }
}

/// Safe `printf` format strings: plain text, `%%`, `%s`, `%d`, `%i`, `%u`,
/// and `\n` / `\t` escapes only (rejects `%b`, `%q`, `%n`, `\x`, octal, etc.).
fn safe_printf_format(fmt: &str) -> bool {
    let mut chars = fmt.chars();
    while let Some(c) = chars.next() {
        match c {
            '%' => {
                if !matches!(chars.next(), Some('%' | 's' | 'd' | 'i' | 'u')) {
                    return false;
                }
            }
            '\\' => {
                if !matches!(chars.next(), Some('n' | 't')) {
                    return false;
                }
            }
            _ => {}
        }
    }
    true
}

fn valid_for_var(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_')
        || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return false;
    }
    if FORBIDDEN_LOOP_VARS.contains(&name) || RESERVED_WORDS.contains(&name) {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    !["git_", "codeflow_", "claude_", "codex_"]
        .iter()
        .any(|prefix| lower.starts_with(prefix))
}

fn is_hex_sha(text: &str) -> bool {
    (4..=64).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_hexdigit())
}

fn long_option_matches(text: &str, full: &str, min_prefix: usize) -> bool {
    let name = text.split_once('=').map_or(text, |(name, _)| name);
    name.len() >= min_prefix && full.starts_with(name)
}

fn forbidden_git_option(sub: &str, text: &str) -> bool {
    match sub {
        "diff" | "log" | "show" => {
            long_option_matches(text, "--output", 4)
                || long_option_matches(text, "--ext-diff", 5)
                || long_option_matches(text, "--textconv", 7)
                || long_option_matches(text, "--no-index", 8)
                || long_option_matches(text, "--pathspec-from-file", 11)
                || text == "-O"
                || text.starts_with("-O")
        }
        "rev-parse" => {
            long_option_matches(text, "--parseopt", 5) || long_option_matches(text, "--sq-quote", 5)
        }
        "rev-list" | "check-ignore" | "check-attr" => long_option_matches(text, "--stdin", 5),
        "cat-file" => {
            long_option_matches(text, "--batch", 4)
                || text.starts_with("--batch-")
                || long_option_matches(text, "--textconv", 7)
                || long_option_matches(text, "--filters", 5)
        }
        _ => false,
    }
}

/// A git revision argument holding an active literal-SHA loop variable:
/// either standalone `$c` / `"$c"` / `${c}` / `"${c}"`, or a revision range
/// (`$c..HEAD`, `$c...HEAD`, `main..$c`, `origin/main...$c`, `$a..$b`) with
/// no path-like join, option prefix, or `REV:PATH` colon.
fn valid_git_loop_var_arg(arg: &Word, active_for_vars: &[String]) -> bool {
    let active_var = |name: &str| active_for_vars.iter().any(|active| active == name);
    if let [Atom::Var(name)] = arg.atoms.as_slice() {
        return active_var(name);
    }
    let mut rendered = String::new();
    let mut var_count = 0usize;
    for atom in &arg.atoms {
        match atom {
            Atom::Var(name) => {
                if !active_var(name) {
                    return false;
                }
                var_count += 1;
                rendered.push('\u{1}');
            }
            Atom::Bare(s) | Atom::Single(s) | Atom::DoubleLiteral(s) => rendered.push_str(s),
            Atom::ExitStatus => return false,
        }
    }
    if var_count == 0 || rendered.starts_with('-') || rendered.contains(':') {
        return false;
    }
    let Some((left, right)) = rendered
        .split_once("...")
        .or_else(|| rendered.split_once(".."))
    else {
        return false;
    };
    let valid_end = |side: &str| {
        side == "\u{1}"
            || (!side.is_empty()
                && !side.contains('\u{1}')
                && !side.starts_with('-')
                && !side.starts_with('.')
                && !side.contains("..")
                && side
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/' | '~')))
    };
    valid_end(left) && valid_end(right)
}

fn has_short_flag(text: &str, needle: char) -> bool {
    text.starts_with('-') && !text.starts_with("--") && text[1..].contains(needle)
}

fn validate_readonly_check(program: &str, args: &[&Word]) -> bool {
    if args.iter().any(|word| word.has_expansions()) {
        return false;
    }
    if matches!(program, "grep" | "egrep" | "fgrep") {
        let mut after_double_dash = false;
        for word in args {
            if let Some(text) = word.literal_text() {
                if text == "--" {
                    after_double_dash = true;
                    continue;
                }
                if !after_double_dash
                    && (text == "--file"
                        || text.starts_with("--file=")
                        || has_short_flag(&text, 'f'))
                {
                    return false;
                }
            }
        }
        return true;
    }
    if program == "tail" {
        let mut after_double_dash = false;
        for word in args {
            if let Some(text) = word.literal_text() {
                if text == "--" {
                    after_double_dash = true;
                    continue;
                }
                if !after_double_dash
                    && (text == "--follow"
                        || text.starts_with("--follow=")
                        || has_short_flag(&text, 'f')
                        || has_short_flag(&text, 'F'))
                {
                    return false;
                }
            }
        }
        return true;
    }
    if READONLY_CHECK_PROGRAMS.contains(&program) {
        return true;
    }
    match program {
        "test" => !args.iter().any(|word| {
            word.literal_text()
                .is_some_and(|text| matches!(text.as_str(), "-v" | "-R"))
        }),
        "[" => {
            args.last().is_some_and(|word| word.is_bare_exact("]"))
                && !args.iter().any(|word| {
                    word.literal_text()
                        .is_some_and(|text| matches!(text.as_str(), "-v" | "-R"))
                })
        }
        "rg" => {
            let mut after_double_dash = false;
            for word in args {
                if let Some(text) = word.literal_text() {
                    if text == "--" {
                        after_double_dash = true;
                        continue;
                    }
                    if !after_double_dash
                        && (text == "--pre"
                            || text.starts_with("--pre=")
                            || text == "--pre-glob"
                            || text.starts_with("--pre-glob=")
                            || text == "--search-zip"
                            || text == "--file"
                            || text.starts_with("--file=")
                            || has_short_flag(&text, 'z')
                            || has_short_flag(&text, 'f'))
                    {
                        return false;
                    }
                }
            }
            true
        }
        "codeflow" => {
            args.first()
                .and_then(|word| word.bare_str())
                .is_some_and(|sub| {
                    matches!(sub, "validate" | "doctor" | "version" | "--version" | "-V")
                })
                && !args.iter().any(|word| {
                    word.literal_text()
                        .is_some_and(|text| text == "--fix" || text.starts_with("--fix="))
                })
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::certifies;

    #[test]
    fn certifies_case_a_readonly_git_loops_and_diffs() {
        for cmd in [
            "for c in abc1234 def5678; do git merge-base --is-ancestor $c HEAD; done; git diff --stat HEAD~1 HEAD -- .github/workflows/",
            "for c in 0123456789abcdef0123456789abcdef01234567 fedcba9876543210fedcba9876543210fedcba98; do git merge-base --is-ancestor \"$c\" HEAD; done && git diff --stat abc1234..HEAD -- .github/workflows/",
            "for c in abc1234 def5678; do git merge-base --is-ancestor \"${c}\" HEAD && echo \"$c: ancestor\" || echo \"$c: not\"; done; git diff --stat origin/main...HEAD -- .github/workflows/",
            "for c in abc1234 def5678; do git --no-pager log -1 --oneline \"$c\"; done",
            "for c in abc1234 def5678; do git diff --stat \"$c\"..HEAD -- .github/workflows/; done",
            "for c in abc1234 def5678\ndo\n  git merge-base --is-ancestor $c HEAD\ndone\ngit diff --stat HEAD~1 HEAD -- .github/workflows/\n",
        ] {
            assert!(certifies(cmd), "expected certified: {cmd}");
        }
    }

    #[test]
    fn certifies_case_b_readonly_checks_with_exit_status_echo() {
        for cmd in [
            "git diff --quiet -- .github/workflows/; echo $?",
            "git merge-base --is-ancestor abc1234 HEAD; echo $?",
            "git status --short; echo \"$?\"",
            "git rev-parse --verify HEAD; echo \"rc=$?\"",
            "grep -q package Cargo.toml; echo $?",
            "rg -q strict_readonly crates/codeflow-core; echo $?",
            "test -f Cargo.toml; echo $?",
            "[ -f Cargo.toml ]; echo $?",
            "ls src; echo $?",
            "codeflow validate --docs; echo $?",
            "git diff --stat HEAD~1 HEAD -- .github/workflows/ | head -n 20; echo $?",
            "for c in abc1234 def5678; do git merge-base --is-ancestor $c HEAD; echo \"$c $?\"; done",
        ] {
            assert!(certifies(cmd), "expected certified: {cmd}");
        }
    }

    #[test]
    fn rejects_all_tamper_redirect_interpreter_dir_and_untrusted_var_forms() {
        for cmd in [
            // Untrusted or out-of-scope variables.
            "for c in abc1234; do git merge-base --is-ancestor $c HEAD; done; echo \"$c\"",
            "for c in abc1234; do git merge-base --is-ancestor $d HEAD; done",
            "for c in .git/config .claude/settings.json; do git merge-base --is-ancestor $c HEAD; done",
            "for c in $(cat .env); do git merge-base --is-ancestor $c HEAD; done",
            "for c in $SHAS; do git merge-base --is-ancestor $c HEAD; done",
            "for c in *; do git merge-base --is-ancestor $c HEAD; done",
            "for c; do git merge-base --is-ancestor $c HEAD; done",
            "for c in ; do git merge-base --is-ancestor $c HEAD; done",
            "for PATH in abc1234; do git merge-base --is-ancestor $PATH HEAD; done",
            "for GIT_DIR in abc1234; do git merge-base --is-ancestor $GIT_DIR HEAD; done",
            "for c in abc1234; do git diff --stat \"$c:.env\" HEAD; done",
            "for c in abc1234; do git diff --stat HEAD -- \"$c\"; done",
            "git diff \"$BASE\"...HEAD",
            "git show \"$SHA\"",
            "echo \"$HOME\"",
            "echo $PATH",
            "git status; echo $? \"$HOME\"",
            "git status; echo \"${?:-.claude/settings.json}\"",
            // Hidden substitutions and shell metacharacters.
            "git status; echo $(rm -rf .git)$?",
            "git status; echo `id`$?",
            "git status; echo $(( $? + 1 ))",
            "git status; echo $'\\x2eclaude' $?",
            "git status; echo $? | sh",
            "git status | echo $?",
            "for c in abc1234; do git merge-base --is-ancestor $c HEAD; done | cat",
            // Redirections.
            "for c in abc1234; do git merge-base --is-ancestor $c HEAD > .claude/settings.json; done",
            "git status; echo $? > .claude/settings.json",
            "git status; echo $? > out.txt",
            "git status; echo $? >> ~/.zshrc",
            "git status 2>&1; echo $?",
            // Directory changes.
            "cd .claude && for c in abc1234; do git merge-base --is-ancestor $c HEAD; done",
            "cd .claude; git status; echo $?",
            "cd \"$D\" && ls; echo $?",
            "pushd .git; git status; echo $?",
            "for c in abc1234; do git -C .claude diff $c HEAD; done",
            // Mutating or dangerous git subcommands / options.
            "for c in abc1234; do git checkout $c; done",
            "for c in abc1234; do git reset --hard $c; done",
            "for c in abc1234; do git config user.name $c; done",
            "for c in abc1234; do git -c core.pager=sh diff $c HEAD; done",
            "for c in abc1234; do git diff --output=.claude/settings.json $c HEAD; done",
            "for c in abc1234; do git diff --out=.claude/settings.json $c HEAD; done",
            "for c in abc1234; do git diff --ext-diff $c HEAD; done",
            "for c in abc1234; do git diff --ext $c HEAD; done",
            "for c in abc1234; do git diff --textconv $c HEAD; done",
            "for c in abc1234; do git diff --textc $c HEAD; done",
            "for c in abc1234; do git diff --no-index $c HEAD; done",
            "for c in abc1234; do git diff -Oorderfile $c HEAD; done",
            "file -C -m magic; echo $?",
            "git branch -D main; echo $?",
            // Interpreters, shells, writers, launchers, functions, assignments.
            "for c in abc1234; do python3 tool.py $c; done",
            "for c in abc1234; do rm -rf $c; done",
            "python3 tool.py; echo $?",
            "sh -c 'true'; echo $?",
            "eval 'git status'; echo $?",
            "git status; 'echo' $?",
            "git status; \"echo\" $?",
            "git status; env echo $?",
            "git status; echo -e '\\x2eclaude' $?",
            "echo() { python3 evil.py \"$@\"; }; true; echo $?",
            "git() { python3 evil.py \"$@\"; }; for c in abc1234; do git merge-base --is-ancestor $c HEAD; done",
            "PATH=/tmp:$PATH; git status; echo $?",
            "FOO=1 git status; echo $?",
            "rm -rf ./build; echo $?",
            "rm -rf \"$D\"; echo $?",
            "sort -o .claude/settings.json Cargo.toml; echo $?",
            "uniq Cargo.toml .claude/settings.json; echo $?",
            "rg --pre sh pattern src; echo $?",
            "test -v 'a[$(id)]'; echo $?",
            "[ -v 'a[$(id)]' ]; echo $?",
            "[[ -n \"$X\" ]]; echo $?",
            "codeflow doctor --fix; echo $?",
            "git status; echo \"../$?\"",
            "git status; echo ~/.git/config",
            "echo exit=$?; git status --short",
            "echo exit=$?; echo exit=$?",
            "git status --short && echo exit=$?",
            "grep -f Cargo.toml src/lib.rs; echo exit=$?",
            "rg -z foo src/; echo exit=$?",
            "tail -f Cargo.toml; echo exit=$?",
        ] {
            assert!(!certifies(cmd), "must NOT certify: {cmd}");
        }
    }
}
