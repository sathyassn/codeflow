//! Commands that end programs by name or pattern (TSK-1830).
//!
//! Several sessions often run under one account on one machine. `pkill`,
//! `killall`, and `kill` given the numbers `pgrep`, `pidof` or `xargs`
//! produce select processes by name or pattern, so one such command can end
//! the builds, test runs, harness sessions and seats of every other session
//! of that account. This classifier finds such a command so exec-guard can
//! refuse it at the level of `security.process_kill` (default `block`).
//!
//! These forms stay allowed, because each names one process the session can
//! know it started, or ends nothing:
//! - `kill` whose every operand is a literal process number (`kill 12345`,
//!   `kill -9 12345`, `kill -s TERM 12345`) or a job of the shell (`%1`);
//! - `kill -0`, which sends signal 0 and ends nothing, with literal
//!   numbers, or stored ones (`$pid`, `${pid}`, `$!`) after `--`;
//! - `pkill -P <pid>`: only the children of one named process, the number
//!   written literally, never with `-v` (which inverts the match) and never
//!   the parent `0` or `1`, whose children are every orphaned program.
//!
//! A `kill` or `pkill` that `xargs` starts is refused whatever is written
//! after it, because `xargs` appends words from its input.
//!
//! Each simple command is read the way git-guard reads it
//! (`simple_commands`: control-structure bodies, groups, substitutions,
//! `bash -c` and `eval` strings and the launcher walk through `env`,
//! `nohup`, `timeout`, `find -exec` and the rest). A form the guard cannot
//! read for certain is reported, never guessed at: a `kill` operand from a
//! variable or a substitution, a `kill` that takes its numbers from its
//! input, an option this grammar does not list. A shell line whose program
//! words cannot all be resolved is judged on its raw words ([`raw_kill`]).
//! An inline interpreter program is judged by its calls that start a
//! program ([`inline_kill`]).
//!
//! The rule covers the command forms it recognizes, not every way to end a
//! program: it looks at the command line, not into a script file, and
//! `launchctl` and `systemctl` are not part of it.
//!
//! The finding carries only a program name from a fixed list, never a word
//! of the command, so the refusal repeats nothing the command wrote.

use crate::hooks::git_guard::{
    is_prefix_launcher, launcher_commands, program_name, simple_commands, COMMAND_CARRIERS,
    OPTION_LAUNCHERS,
};

/// A command that ends programs by name or pattern.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessKill {
    /// The program that ends them, from a fixed list: `pkill`, `killall`,
    /// `killall5`, `skill` or `kill`.
    pub program: &'static str,
}

/// The programs that select processes only by name or pattern.
const BY_NAME: &[&str] = &["pkill", "killall", "killall5", "skill"];

/// The programs whose output names processes by pattern.
const PRODUCERS: &[&str] = &["pgrep", "pidof", "xargs"];

/// The first command in `command` that ends programs by name or pattern.
#[must_use]
pub fn process_kill(command: &str) -> Option<ProcessKill> {
    find(command, 0, false)
}

/// How deep carried commands are read before the raw text decides.
const DEPTH: usize = 4;

/// The programs that end processes; under `xargs` each of them refuses.
const KILLERS: &[&str] = &["kill", "pkill", "killall", "killall5", "skill"];

/// [`process_kill`] of a line at a carrying depth. `fed`: the line is a
/// command `xargs` runs, through any shell body or wrapper, so every kill
/// in it may get words from that input.
fn find(command: &str, depth: usize, fed: bool) -> Option<ProcessKill> {
    let raw = |text: &str| if fed { fed_raw(text) } else { raw_kill(text) };
    if depth > DEPTH {
        return raw(command);
    }
    let mut unresolved = false;
    for simple in simple_commands(command) {
        let Some(program) = simple.words.first() else {
            unresolved = true;
            continue;
        };
        if program.contains(['$', '`']) || program.chars().any(char::is_control) {
            unresolved = true;
            continue;
        }
        let name = program_name(program);
        // The shared reader returns a carrier such as `setsid` or `xargs`
        // marked unresolved, with its carried command as a command of its
        // own; [`carried`] reads the carrier by its own grammar and judges
        // its raw words where it cannot, so that mark alone does not send
        // the whole line to the raw reading.
        if COMMAND_CARRIERS.contains(&name) {
            if let Some(found) = carried(name, &simple.words, depth, fed) {
                return Some(found);
            }
            continue;
        }
        unresolved |= simple.guessed;
        if let Some(program) = judge(name, &simple.words[1..], fed) {
            return Some(ProcessKill { program });
        }
    }
    if unresolved {
        raw(command)
    } else {
        None
    }
}

/// The raw reading of text that `xargs` feeds: any program that ends
/// processes named anywhere in it refuses.
fn fed_raw(text: &str) -> Option<ProcessKill> {
    let all = raw_words(text);
    KILLERS
        .iter()
        .find(|killer| all.contains(killer))
        .map(|program| ProcessKill { program })
}

/// The raw-word reading of a shell line whose program words the guard
/// cannot all resolve, where any word may be the program: it names
/// `pkill`, `killall`, `killall5` or `skill`, or names `kill` together with
/// `pgrep`, `pidof` or `xargs`. A word inside a quoted message on such a
/// line counts too, because the guard cannot tell it from a program word.
#[must_use]
pub fn raw_kill(text: &str) -> Option<ProcessKill> {
    let words = raw_words(text);
    if let Some(program) = BY_NAME.iter().find(|name| words.contains(name)) {
        return Some(ProcessKill { program });
    }
    let fed = words.iter().any(|word| PRODUCERS.contains(word));
    (fed && words.contains(&"kill")).then_some(ProcessKill { program: "kill" })
}

/// The words of a text split at every character outside names and paths,
/// each read by its base name, so `'/usr/bin/kill'` gives `kill`.
fn raw_words(text: &str) -> Vec<&str> {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '/' | '-')))
        .filter(|word| !word.is_empty())
        .map(|word| word.rsplit('/').next().unwrap_or(word))
        .collect()
}

/// The names whose call starts a program, in the languages inline code is
/// written in: Python (`os.system`, `os.popen`, `subprocess.*`, `os.exec*`,
/// `os.spawn*`), JavaScript (`child_process`: `exec`, `execSync`, `spawn`,
/// `execFile`), Perl and Ruby (`system`, `exec`, `qx`, `%x`, backticks),
/// PHP (`shell_exec`, `passthru`, `proc_open`, `popen`).
const LAUNCH_CALLS: &[&str] = &[
    "system",
    "popen",
    "Popen",
    "exec",
    "execl",
    "execlp",
    "execle",
    "execv",
    "execvp",
    "execvpe",
    "execve",
    "execSync",
    "execFile",
    "execFileSync",
    "spawn",
    "spawnSync",
    "spawnl",
    "spawnlp",
    "spawnv",
    "spawnvp",
    "run",
    "call",
    "check_call",
    "check_output",
    "getoutput",
    "getstatusoutput",
    "shell_exec",
    "passthru",
    "proc_open",
    "qx",
];

/// The names in [`LAUNCH_CALLS`] that start a program only after one of
/// these prefixes, since alone they name ordinary functions.
const PREFIXED_CALLS: &[(&str, &[&str])] = &[("run", &["subprocess."]), ("call", &["subprocess."])];

/// A kill by name or pattern that an inline interpreter program starts
/// (TSK-1830), read the way the started program reads it:
/// - a list of literal strings (`subprocess.run(['echo', 'skill'])`, or
///   Perl's `system("kill", "123")`) runs its first element with the rest as
///   arguments, so only the first element is the program;
/// - one literal string (`os.system('...')`), backticks, `qx` and `%x` are
///   shell text, read as a shell line by [`process_kill`].
///
/// A call whose argument the guard cannot read as literal text, such as a
/// variable or a formatted string, may run any command, so the program is
/// then judged by all its words ([`raw_kill`]). Text that only holds the
/// word, with no such call, is no kill.
///
/// `javascript`: a JavaScript interpreter (`node`, `deno`) runs the code,
/// which the caller takes from the program started, never from the code's
/// words. Such a program is judged by its words alone
/// ([`javascript_kill`]).
#[must_use]
pub fn inline_kill(code: &str, javascript: bool) -> Option<ProcessKill> {
    if javascript {
        return javascript_kill(code);
    }
    let mut unread = false;
    for launch in launch_arguments(code, true) {
        let line = match launch {
            Some(Launch::Shell(text)) => Some(text),
            Some(Launch::Call(text)) => call_line(&text),
            None => None,
        };
        match line {
            Some(line) => {
                if let Some(found) = process_kill(&line) {
                    return Some(found);
                }
            }
            None => unread = true,
        }
    }
    if unread {
        raw_kill(code)
    } else {
        None
    }
}

/// The words that start a program in JavaScript: the `child_process`
/// calls, and with them `Bun.$` and a `$` template (`` $`...` ``).
const JAVASCRIPT_STARTS: &[&str] = &[
    "exec",
    "execSync",
    "execFile",
    "execFileSync",
    "spawn",
    "spawnSync",
    "fork",
];

/// A kill in a JavaScript program, judged by its words alone: the program
/// names a word that starts a program ([`JAVASCRIPT_STARTS`], `Bun.$`, a
/// `$` template) and a command that ends processes by name ([`raw_kill`]).
/// Comments, strings, templates and regular expressions are not read
/// apart, so a comment that names such a command beside a real start call
/// is refused too; a program without a start word passes.
///
/// A program with a start word also has each literal call read the way
/// `kill` reads its arguments ([`process_kill`]), with no string or comment
/// read apart, so `execSync("kill -9 -1234")`, which ends a process group,
/// is refused while `execSync("kill 12345")` passes. A list of arguments,
/// as in `spawnSync("kill", ["-9", "-1234"])`, is judged by its words: the
/// word `kill` with a literal group number ([`group_number`]) refuses.
fn javascript_kill(code: &str) -> Option<ProcessKill> {
    let starts = code
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .any(|word| JAVASCRIPT_STARTS.contains(&word))
        || code.contains("Bun.$")
        || code.contains("$`");
    if !starts {
        return None;
    }
    let words = raw_words(code);
    if words.contains(&"kill") && words.iter().any(|word| group_number(word)) {
        return Some(ProcessKill { program: "kill" });
    }
    raw_kill(code).or_else(|| {
        launch_arguments(code, false)
            .into_iter()
            .flatten()
            .filter_map(|launch| match launch {
                Launch::Shell(text) => Some(text),
                Launch::Call(text) => call_line(&text),
            })
            .find_map(|line| process_kill(&line))
    })
}

/// A literal negative number that names a process group or every process
/// to `kill`: `-1`, or one beyond the signal numbers (above 64). `-9` and
/// `-15` stay signal options, so ending one process by its number passes.
fn group_number(word: &str) -> bool {
    word.strip_prefix('-')
        .filter(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
        .is_some_and(|digits| {
            digits.len() > 2 || digits.parse::<u32>().is_ok_and(|n| n == 1 || n > 64)
        })
}

/// What starts a program in inline code.
enum Launch {
    /// Shell text: between backticks, or after `qx` or `%x`.
    Shell(String),
    /// The argument text of a call ([`LAUNCH_CALLS`]).
    Call(String),
}

/// The shell line a call's argument runs, or `None` when its argument is
/// not only literal text. A list of literals, or more than one literal,
/// is a program and its arguments, quoted so the shell reader takes them
/// as they are; one literal alone is shell text, and with `shell=True` the
/// first element is. Keyword arguments with a literal value (`check=True`,
/// `shell=True`) are allowed after them; any other value, such as
/// `shell=flag`, leaves the call unread.
fn call_line(argument: &str) -> Option<String> {
    let items = top_level_items(argument)?;
    let (first, rest) = items.split_first()?;
    let first = first.trim_ascii();
    let mut literals_listed = false;
    let (elements, rest) = if first.starts_with(['[', '(']) {
        (literal_list(first)?, rest)
    } else {
        let mut literals: Vec<String> = items
            .iter()
            .map_while(|item| string_literal(item.trim_ascii()))
            .collect();
        let mut count = literals.len();
        // A program and a list of its arguments, as JavaScript's
        // `spawnSync("kill", ["-9", "0"])` and `execFile` write it.
        if count == 1 {
            if let Some(listed) = items
                .get(1)
                .and_then(|item| literal_list(item.trim_ascii()))
            {
                literals.extend(listed);
                literals_listed = true;
                count = 2;
            }
        }
        (literals, &items[count.max(1)..])
    };
    if elements.is_empty() || !rest.iter().all(|item| literal_keyword(item.trim_ascii())) {
        return None;
    }
    // `shell=True` runs the first element, or the single text, as shell
    // text; a value that is not a literal never reaches here.
    let shell = rest.iter().any(|item| {
        item.split_once('=').is_some_and(|(name, value)| {
            name.trim_ascii() == "shell" && value.trim_ascii() == "True"
        })
    });
    if shell {
        return elements.first().cloned();
    }
    let listed = first.starts_with(['[', '(']) || literals_listed || elements.len() > 1;
    Some(if listed {
        quoted(&elements)
    } else {
        elements.concat()
    })
}

/// The texts of a list or tuple of plain string literals (`['-9', '0']`),
/// or `None` for anything else.
fn literal_list(item: &str) -> Option<Vec<String>> {
    let inner = item
        .strip_prefix(['[', '('])
        .and_then(|inner| inner.strip_suffix([']', ')']))?;
    top_level_items(inner)?
        .iter()
        .map(|item| string_literal(item.trim_ascii()))
        .collect()
}

/// The items of a text split at top-level commas, outside quotes and
/// brackets; `None` when a quote or bracket does not close.
fn top_level_items(text: &str) -> Option<Vec<String>> {
    let mut items = Vec::new();
    let mut current = String::new();
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for c in text.chars() {
        current.push(c);
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '"' | '\'' => quote = Some(c),
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.checked_sub(1)?,
            ',' if depth == 0 => {
                current.pop();
                items.push(std::mem::take(&mut current));
            }
            _ => {}
        }
    }
    if quote.is_some() || depth != 0 {
        return None;
    }
    if !current.trim_ascii().is_empty() {
        items.push(current);
    }
    Some(items)
}

/// The text of one plain string literal (`'...'` or `"..."`, with backslash
/// escapes), or `None` for anything else: a name, a call, a prefixed or
/// formatted string, or literals joined by an operator.
fn string_literal(item: &str) -> Option<String> {
    let mut chars = item.chars();
    let quote = chars.next().filter(|c| matches!(c, '"' | '\''))?;
    let mut out = String::new();
    let mut escaped = false;
    for (at, c) in chars.by_ref().enumerate() {
        if escaped {
            out.push(c);
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == quote {
            return (item.chars().count() == at + 2).then_some(out);
        } else {
            out.push(c);
        }
    }
    None
}

/// A keyword argument with a literal value: `name=True`, `name=False`,
/// `name=None`, a number or a string literal.
fn literal_keyword(item: &str) -> bool {
    let Some((name, value)) = item.split_once('=') else {
        return false;
    };
    let name = name.trim_ascii();
    let value = value.trim_ascii();
    !name.is_empty()
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && (matches!(value, "True" | "False" | "None" | "true" | "false")
            || (!value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()))
            || string_literal(value).is_some())
}

/// The launches in `code`: each call that starts a program, with its
/// argument text, and each shell text between backticks or after `qx` or
/// `%x`; `None` for one whose end the reader cannot find.
/// A call written inside a string literal or a comment, such as a log
/// message or documentation that shows one, is text and starts nothing
/// ([`code_positions`]). `text_apart`: false reads every byte as code, for a
/// JavaScript program whose strings and comments are not read apart.
fn launch_arguments(code: &str, text_apart: bool) -> Vec<Option<Launch>> {
    let bytes = code.as_bytes();
    let is_code = if text_apart {
        let Some(is_code) = code_positions(code) else {
            return vec![None];
        };
        is_code
    } else {
        vec![true; bytes.len()]
    };
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let c = bytes[at];
        if !is_code[at] {
            at += 1;
            continue;
        }
        if c == b'`' {
            let Some(end) = code[at + 1..].find('`') else {
                out.push(None);
                break;
            };
            out.push(Some(Launch::Shell(code[at + 1..at + 1 + end].to_string())));
            at += end + 2;
            continue;
        }
        if c == b'%' && bytes.get(at + 1) == Some(&b'x') {
            out.push(statement_after(code, at + 2).map(Launch::Shell));
            at += 2;
            continue;
        }
        if !(c.is_ascii_alphabetic() || c == b'_') {
            at += 1;
            continue;
        }
        let start = at;
        while at < bytes.len()
            && (bytes[at].is_ascii_alphanumeric() || matches!(bytes[at], b'_' | b'.'))
        {
            at += 1;
        }
        let path = &code[start..at];
        let name = path.rsplit('.').next().unwrap_or(path);
        if !LAUNCH_CALLS.contains(&name) {
            continue;
        }
        // A bare `run` or `call` counts once the program names the module
        // anywhere, as after `from subprocess import run` or an alias.
        let prefixed = PREFIXED_CALLS
            .iter()
            .find(|(called, _)| *called == name)
            .is_none_or(|(_, prefixes)| {
                prefixes.iter().any(|prefix| {
                    path.starts_with(prefix) || code.contains(prefix.trim_end_matches('.'))
                })
            });
        if !prefixed {
            continue;
        }
        let rest = code[at..].trim_start_matches([' ', '\t']);
        let next = rest.chars().next();
        if next == Some('(') || matches!(next, Some('"' | '\'' | '{' | '[')) || name == "qx" {
            let argument = statement_after(code, code.len() - rest.len());
            out.push(if name == "qx" {
                argument.map(Launch::Shell)
            } else {
                argument.map(Launch::Call)
            });
        }
    }
    out
}

/// Which bytes of a program that is not JavaScript are code, as opposed to
/// the inside of a string literal or a comment. Where the reader is not
/// sure, the text is code, so a call is refused rather than missed:
/// - `'...'`, `"..."` and Python's `'''...'''` and `"""..."""`, with
///   backslash escapes, are string literals;
/// - `#` at the start of a line starts a comment to the line end (Python,
///   Ruby, Perl, `PowerShell`); a `#` after code stays code, since it can
///   stand inside a regular expression or a quote-like form of Perl or
///   Ruby;
/// - backticks hold shell text, which stays code ([`launch_arguments`]).
///
/// `None` when a string or a backtick does not close, so the reader cannot
/// tell text from code.
fn code_positions(code: &str) -> Option<Vec<bool>> {
    let bytes = code.as_bytes();
    let mut is_code = vec![true; bytes.len()];
    let line_start = |at: usize| {
        bytes[..at]
            .iter()
            .rev()
            .take_while(|b| **b != b'\n')
            .all(|b| matches!(b, b' ' | b'\t'))
    };
    let mut at = 0;
    while at < bytes.len() {
        let c = bytes[at];
        let end = match c {
            b'`' => {
                at += 1 + code[at + 1..].find('`')? + 1;
                continue;
            }
            b'"' | b'\'' => {
                let triple = bytes[at..].starts_with(&[c, c, c]);
                let open = if triple { 3 } else { 1 };
                let mut pos = at + open;
                loop {
                    match bytes.get(pos) {
                        None => return None,
                        Some(b'\\') => pos += 2,
                        Some(_) if triple && bytes[pos..].starts_with(&[c, c, c]) => break pos + 3,
                        Some(&b) if !triple && b == c => break pos + 1,
                        Some(_) => pos += 1,
                    }
                }
            }
            b'#' if line_start(at) => code[at..].find('\n').map_or(bytes.len(), |end| at + end),
            _ => {
                at += 1;
                continue;
            }
        };
        let end = end.min(bytes.len());
        is_code[at..end].iter_mut().for_each(|b| *b = false);
        at = end;
    }
    Some(is_code)
}

/// The argument from `at`: inside balanced brackets when it opens one,
/// else up to the end of the statement (`;` or a line end) outside quotes;
/// `None` when the brackets or quotes never close.
fn statement_after(code: &str, at: usize) -> Option<String> {
    let text = &code[at..];
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    let opens = text.starts_with(['(', '{', '[']);
    for (pos, c) in text.char_indices() {
        if let Some(q) = quote {
            if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '"' | '\'' => quote = Some(c),
            '(' | '{' | '[' => depth += 1,
            ')' | '}' | ']' => {
                depth = depth.checked_sub(1)?;
                if opens && depth == 0 {
                    return Some(text[1..pos].to_string());
                }
            }
            ';' | '\n' if !opens && depth == 0 => return Some(text[..pos].to_string()),
            _ => {}
        }
    }
    (!opens && quote.is_none() && depth == 0).then(|| text.to_string())
}

/// A kill among the commands a carrier runs: `xargs`, `find -exec` and
/// the other carriers git-guard reads ([`COMMAND_CARRIERS`]). Each carried
/// command is read again as a line, so its own launchers are walked; one
/// the carrier's grammar cannot place is judged on the raw text of the
/// whole carrier command, in which `xargs` counts as a producer. A carried
/// command that was read and holds no kill is no kill: the raw text decides
/// only when the carrier could not be read. What `xargs` starts is read as
/// fed from its input, and `fed` passes that mark on.
fn carried(name: &str, words: &[String], depth: usize, fed: bool) -> Option<ProcessKill> {
    let args = &words[1..];
    let whole = || {
        let line = words.join(" ");
        if fed {
            fed_raw(&line)
        } else {
            raw_kill(&line)
        }
    };
    match name {
        "xargs" => match crate::security::outward::skip_launcher_options_exact("xargs", args) {
            Some(from) if from < args.len() => fed_kill(&args[from..], depth),
            Some(_) => None,
            None => whole(),
        },
        "find" => {
            let mut at = 0;
            while at < args.len() {
                if matches!(args[at].as_str(), "-exec" | "-execdir" | "-ok" | "-okdir") {
                    let end = args[at + 1..]
                        .iter()
                        .position(|word| word == ";" || word == "+")
                        .map_or(args.len(), |end| at + 1 + end);
                    if let Some(found) = find(&quoted(&args[at + 1..end]), depth + 1, fed) {
                        return Some(found);
                    }
                    at = end;
                }
                at += 1;
            }
            None
        }
        _ if COMMAND_CARRIERS.contains(&name) => {
            let texts = launcher_commands(name, args);
            if texts.is_empty() {
                // The carrier's grammar could not place its command.
                whole()
            } else {
                texts.iter().find_map(|text| find(text, depth + 1, fed))
            }
        }
        _ => None,
    }
}

/// The command `xargs` runs, whose words come after its options: it
/// appends words from its input, so a killer it runs refuses whatever is
/// written after it. The program is found by walking the launchers a
/// carried command commonly stands behind (`sudo`, `doas`, `env`, `nice`,
/// `timeout`, `nohup`, `command`, `time`), each with its own options, and
/// a shell's `-c` text is read as a shell line. A walk this grammar cannot
/// finish (an option it does not list, `env -S`, a shell running a script)
/// leaves the program unknown, so then every word is judged and a killer
/// named anywhere refuses.
fn fed_kill(words: &[String], depth: usize) -> Option<ProcessKill> {
    match fed_program(words) {
        Some(FedProgram::Runs(at)) => {
            let program = program_name(&words[at]);
            if let Some(program) = judge(program, &words[at + 1..], true) {
                return Some(ProcessKill { program });
            }
            find(&quoted(&words[at..]), depth + 1, true)
        }
        // The mark stays through a shell body and a second wrapper.
        Some(FedProgram::Shell(text)) => find(&text, depth + 1, true),
        Some(FedProgram::Nothing) => None,
        None => fed_raw(&words.join(" ")),
    }
}

/// Where the walk of [`fed_kill`] ends.
enum FedProgram {
    /// The program is the word at this index.
    Runs(usize),
    /// A shell runs this `-c` text.
    Shell(String),
    /// No program runs (`command -v`).
    Nothing,
}

/// The program behind the launchers of a carried command, or `None` when
/// the walk cannot be finished.
fn fed_program(words: &[String]) -> Option<FedProgram> {
    let mut at = 0;
    for _ in 0..8 {
        let word = words.get(at)?;
        let name = program_name(word);
        let rest = &words[at + 1..];
        let after = match name {
            "sudo" | "doas" => {
                options_end(rest, SUDO_VALUED, SUDO_FLAGS).map(|end| skip_assignments(rest, end))?
            }
            "env" => options_end(
                rest,
                &["-u", "--unset", "-C", "--chdir"],
                &[
                    "-i",
                    "--ignore-environment",
                    "-",
                    "-0",
                    "--null",
                    "-v",
                    "--debug",
                ],
            )
            .map(|end| skip_assignments(rest, end))?,
            // `nice -n 5` or the older `nice -5`.
            "nice" => options_end(rest, &["-n", "--adjustment"], &[]).or_else(|| {
                rest.first()
                    .filter(|w| {
                        w.starts_with('-')
                            && w.len() > 1
                            && w[1..].bytes().all(|b| b.is_ascii_digit())
                    })
                    .map(|_| 1)
            })?,
            "timeout" => options_end(
                rest,
                &["-s", "--signal", "-k", "--kill-after"],
                &["--preserve-status", "--foreground", "-v", "--verbose"],
            )
            .map(|end| end + 1)?,
            "stdbuf" => options_end(
                rest,
                &["-i", "--input", "-o", "--output", "-e", "--error"],
                &[],
            )?,
            "nohup" => options_end(rest, &[], &[])?,
            "command" => {
                if rest
                    .first()
                    .is_some_and(|w| matches!(w.as_str(), "-v" | "-V"))
                {
                    return Some(FedProgram::Nothing);
                }
                options_end(rest, &[], &["-p"])?
            }
            "time" => options_end(
                rest,
                &["-o", "--output"],
                &[
                    "-p",
                    "--portability",
                    "-a",
                    "--append",
                    "-v",
                    "--verbose",
                    "-l",
                ],
            )?,
            "sh" | "bash" | "zsh" | "dash" | "ksh" => {
                return match rest {
                    [flag, text, ..] if flag == "-c" => Some(FedProgram::Shell(text.clone())),
                    _ => None,
                };
            }
            // A launcher of the shared walk ([`is_prefix_launcher`],
            // [`OPTION_LAUNCHERS`], `env`, `busybox`) with no option table
            // here leaves the program unknown.
            _ if is_prefix_launcher(word)
                || OPTION_LAUNCHERS.contains(&name)
                || name == "busybox" =>
            {
                return None;
            }
            _ => return Some(FedProgram::Runs(at)),
        };
        at += 1 + after;
    }
    None
}

/// The `sudo` and `doas` options that take a value, short and long.
const SUDO_VALUED: &[&str] = &[
    "-u",
    "--user",
    "-g",
    "--group",
    "-h",
    "--host",
    "-p",
    "--prompt",
    "-C",
    "--close-from",
    "-U",
    "--other-user",
    "-r",
    "--role",
    "-t",
    "--type",
    "-T",
    "--command-timeout",
    "-D",
    "--chdir",
    "--preserve-env",
];

/// The `sudo` and `doas` options that take none, short and long.
const SUDO_FLAGS: &[&str] = &[
    "-E",
    "--preserve-env",
    "-H",
    "--set-home",
    "-n",
    "--non-interactive",
    "-S",
    "--stdin",
    "-b",
    "--background",
    "-k",
    "--reset-timestamp",
    "-K",
    "--remove-timestamp",
    "-P",
    "--preserve-groups",
    "-A",
    "--askpass",
    "-B",
    "--bell",
    "-N",
    "--no-update",
];

/// The index in `rest` of the first word after a launcher's options, read
/// by the given lists, `--` ending them; `None` for an option outside the
/// lists. A listed option that takes a value is also read as `--name=value`
/// and, for a short one, with the value attached (`-o0`).
fn options_end(rest: &[String], valued: &[&str], flags: &[&str]) -> Option<usize> {
    let mut at = 0;
    while let Some(word) = rest.get(at) {
        if word == "--" {
            return Some(at + 1);
        }
        if !word.starts_with('-') || word == "-" && !flags.contains(&"-") {
            return Some(at);
        }
        if flags.contains(&word.as_str()) {
            at += 1;
        } else if valued.contains(&word.as_str()) {
            at += 2;
        } else if valued.iter().any(|v| {
            v.len() == 2 && word.len() > 2 && !word.starts_with("--") && word.starts_with(v)
        }) {
            at += 1;
        } else if let Some((name, _)) = word.split_once('=') {
            if !valued.contains(&name) {
                return None;
            }
            at += 1;
        } else {
            return None;
        }
    }
    Some(at)
}

/// The index after the `NAME=value` words from `from`.
fn skip_assignments(rest: &[String], from: usize) -> usize {
    let mut at = from;
    while rest.get(at).is_some_and(|word| {
        word.split_once('=').is_some_and(|(name, _)| {
            !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
    }) {
        at += 1;
    }
    at
}

/// Words as one shell line that gives them back unchanged.
fn quoted(words: &[String]) -> String {
    words
        .iter()
        .map(|word| format!("'{}'", word.replace('\'', "'\\''")))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The program, from a fixed list, of a simple command that ends programs
/// by name or pattern, or `None` when it is allowed or is no process kill.
/// `fed`: `xargs` runs it and appends words from its input.
fn judge(name: &str, args: &[String], fed: bool) -> Option<&'static str> {
    match name {
        "pkill" if !fed && pkill_children_only(args) => None,
        "pkill" => Some("pkill"),
        "killall" => Some("killall"),
        "killall5" => Some("killall5"),
        "skill" => Some("skill"),
        "kill" if fed || kill_literal(args).is_err() => Some("kill"),
        _ => None,
    }
}

/// A positive process number written literally, other than `0` and `1`
/// where `allow_one` is false. A leading zero, a sign or anything else is
/// not one.
fn literal_number(word: &str, allow_one: bool) -> bool {
    !word.is_empty()
        && word.len() <= 10
        && word.bytes().all(|b| b.is_ascii_digit())
        && !word.starts_with('0')
        && (allow_one || word != "1")
}

/// A job of the shell the command runs in: `%1`, `%+`, `%-` or `%%`.
fn job_spec(word: &str) -> bool {
    match word.strip_prefix('%') {
        Some(rest) => matches!(rest, "+" | "-" | "%") || literal_number(rest, true),
        None => false,
    }
}

/// The signal names `kill` and `pkill` take after a single `-`, with or
/// without the `SIG` prefix, in any case.
fn signal_name(word: &str) -> bool {
    const NAMES: &[&str] = &[
        "HUP", "INT", "QUIT", "ILL", "TRAP", "ABRT", "IOT", "EMT", "FPE", "KILL", "BUS", "SEGV",
        "SYS", "PIPE", "ALRM", "TERM", "URG", "STOP", "TSTP", "CONT", "CHLD", "CLD", "TTIN",
        "TTOU", "IO", "POLL", "XCPU", "XFSZ", "VTALRM", "PROF", "WINCH", "INFO", "USR1", "USR2",
        "PWR", "STKFLT",
    ];
    let upper = word.to_ascii_uppercase();
    let name = upper.strip_prefix("SIG").unwrap_or(&upper);
    NAMES.contains(&name)
        || (!name.is_empty() && name.len() <= 3 && name.bytes().all(|b| b.is_ascii_digit()))
}

/// Whether a `kill` ends only processes named by literal numbers: `Ok`
/// when it does, or lists signals; otherwise why not.
///
/// The grammar is the shared one of the shell builtins and `/bin/kill`:
/// one signal option first (`-9`, `-KILL`, `-s NAME`, `-n NUMBER`,
/// `--signal NAME`), an optional `--`, then the operands. A word after the
/// first signal option is an operand, so `kill -9 -1` names the process
/// `-1`, which is every process the account may signal, and refuses.
fn kill_literal(args: &[String]) -> Result<(), &'static str> {
    const NOT_LITERAL: &str =
        "its process numbers are not written literally, so they may come from \
         `pgrep`, `pidof`, `xargs`, a variable or a substitution";
    let mut at = 0;
    if let Some(first) = args.first() {
        match first.as_str() {
            "-l" | "-L" | "--list" | "--table" => return Ok(()),
            "-s" | "-n" | "--signal" => {
                if args.get(1).is_some_and(|value| signal_name(value)) {
                    at = 2;
                } else {
                    return Err(NOT_LITERAL);
                }
            }
            flag if flag.starts_with("--signal=") => {
                if signal_name(&flag["--signal=".len()..]) {
                    at = 1;
                } else {
                    return Err(NOT_LITERAL);
                }
            }
            "--" => {}
            "-n0" => at = 1,
            flag if flag.starts_with('-') && flag.len() > 1 => {
                if signal_name(&flag[1..]) {
                    at = 1;
                } else {
                    return Err(NOT_LITERAL);
                }
            }
            _ => {}
        }
    }
    let ended = args.get(at).is_some_and(|word| word == "--");
    if ended {
        at += 1;
    }
    let operands = args.get(at..).unwrap_or_default();
    if signal_zero(args)
        && !operands.is_empty()
        && operands.iter().all(|word| {
            // Signal 0 to the target `0`, the caller's own group, only
            // asks whether it exists.
            word == "0"
                || literal_number(word, true)
                || job_spec(word)
                || (ended && stored_number(word))
        })
    {
        return Ok(());
    }
    if operands.is_empty() {
        return Err("it takes its process numbers from its input, as under `xargs`");
    }
    for operand in operands {
        if operand == "0" || operand.starts_with('-') {
            return Err(
                "it names a process group or every process (`0`, `-1` or a negative number), \
                 which can hold the programs of other sessions",
            );
        }
        if !(literal_number(operand, true) || job_spec(operand)) {
            return Err(NOT_LITERAL);
        }
    }
    Ok(())
}

/// Whether the first option of a `kill` sends signal 0, which ends nothing
/// and only asks whether the process exists: `-0`, `-s 0`, `-n 0`, `-n0`,
/// `--signal 0` or `--signal=0`.
fn signal_zero(args: &[String]) -> bool {
    match args {
        [flag, value, ..] if matches!(flag.as_str(), "-s" | "-n" | "--signal") => value == "0",
        [flag, ..] => matches!(flag.as_str(), "-0" | "-n0" | "--signal=0"),
        [] => false,
    }
}

/// One stored number as an operand of `kill -0 --`: `$name`, `${name}` or
/// `$!`, quoted or not. Only after `--`, since before it a stored value
/// such as `-s 9` is read as an option and the shell's `kill` takes a later
/// signal option as the new signal.
fn stored_number(word: &str) -> bool {
    let word = word
        .strip_prefix('"')
        .and_then(|inner| inner.strip_suffix('"'))
        .unwrap_or(word);
    let name = |text: &str| {
        !text.is_empty()
            && !text.starts_with(|c: char| c.is_ascii_digit())
            && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    word == "$!"
        || word.strip_prefix('$').is_some_and(|rest| {
            name(rest)
                || rest
                    .strip_prefix('{')
                    .and_then(|rest| rest.strip_suffix('}'))
                    .is_some_and(name)
        })
}

/// `pkill` short options that take a value: the rest of the word or the next one.
const PKILL_VALUE: &[char] = &['F', 'g', 'G', 'M', 'N', 'P', 's', 't', 'u', 'U', 'r'];
/// `pkill` short options that take none. `-q` is a value option in procps and a
/// flag in BSD, so it is in neither list and is not read.
const PKILL_FLAG: &[char] = &[
    'a', 'f', 'i', 'I', 'l', 'n', 'o', 'x', 'c', 'e', 'A', 'H', 'L', 'w',
];
/// `pkill` long options that take a value.
const PKILL_LONG_VALUE: &[&str] = &[
    "--signal",
    "--pgroup",
    "--group",
    "--parent",
    "--session",
    "--terminal",
    "--euid",
    "--uid",
    "--pidfile",
    "--runstates",
    "--ns",
    "--nslist",
    "--cgroup",
    "--env",
];
/// `pkill` long options that take none.
const PKILL_LONG_FLAG: &[&str] = &[
    "--full",
    "--exact",
    "--newest",
    "--oldest",
    "--echo",
    "--count",
    "--ignore-case",
    "--logpidfile",
    "--ignore-ancestors",
    "--require-handler",
    "--lightweight",
];

/// Whether a `pkill` ends only the children of named processes: a
/// `-P`/`--parent` list of literal numbers other than `0` and `1`, no `-v`,
/// and only options this grammar lists, read by both the procps and the
/// BSD `pkill` grammars. Anything else is not that form.
fn pkill_children_only(args: &[String]) -> bool {
    let mut parents: Vec<String> = Vec::new();
    let mut at = 0;
    let mut options = true;
    // BSD `pkill` reads options only before the first pattern and takes a
    // later `-P 4242` as two more patterns, while procps reads it as an
    // option; an option after a pattern is read by neither for certain.
    let mut pattern_seen = false;
    while at < args.len() {
        let arg = args[at].as_str();
        at += 1;
        if !options || arg == "-" || !arg.starts_with('-') {
            pattern_seen = true;
            continue;
        }
        if pattern_seen {
            return false;
        }
        if arg == "--" {
            options = false;
            continue;
        }
        if at == 1 && signal_name(&arg[1..]) {
            continue;
        }
        if let Some(long) = arg.strip_prefix("--") {
            let (name, inline) = match long.split_once('=') {
                Some((name, value)) => (format!("--{name}"), Some(value)),
                None => (arg.to_string(), None),
            };
            if PKILL_LONG_FLAG.contains(&name.as_str()) && inline.is_none() {
                continue;
            }
            if !PKILL_LONG_VALUE.contains(&name.as_str()) {
                return false;
            }
            let value = match inline {
                Some(value) => value,
                None => match args.get(at) {
                    Some(value) => {
                        at += 1;
                        value.as_str()
                    }
                    None => return false,
                },
            };
            if name == "--parent" {
                parents.push(value.to_string());
            }
            continue;
        }
        let cluster: Vec<char> = arg[1..].chars().collect();
        for (pos, c) in cluster.iter().enumerate() {
            if PKILL_FLAG.contains(c) {
                continue;
            }
            if !PKILL_VALUE.contains(c) {
                return false;
            }
            let rest: String = cluster[pos + 1..].iter().collect();
            let value = if rest.is_empty() {
                match args.get(at) {
                    Some(value) => {
                        at += 1;
                        value.clone()
                    }
                    None => return false,
                }
            } else {
                rest
            };
            if *c == 'P' {
                parents.push(value);
            }
            break;
        }
    }
    !parents.is_empty()
        && parents
            .iter()
            .all(|list| !list.is_empty() && list.split(',').all(|pid| literal_number(pid, false)))
}

/// TSK-1830 AC-1 and AC-2: every refused and allowed form, read as a
/// whole line.
#[cfg(test)]
pub(crate) const REFUSED_FORMS: &[&str] = &[
    "pkill -f cargo",
    "pkill cargo",
    "pkill -9 -f 'codeflow test'",
    "pkill -KILL -x rustc",
    "/usr/bin/pkill -f cargo",
    "killall cargo",
    "killall -9 node",
    "killall",
    "killall -l",
    "killall5 -9",
    "skill -KILL cargo",
    "kill $(pgrep -f name)",
    "kill -9 $(pgrep -f name)",
    "kill `pidof cargo`",
    "pgrep -f name | xargs kill",
    "pgrep -f name | xargs kill -9",
    "pidof cargo | xargs -n1 kill",
    "lsof -ti:3000 | xargs kill",
    "kill $pid",
    "kill -9 \"$PID\"",
    "kill -9 $$",
    "kill -9 -1",
    "kill -- -1",
    "kill 0",
    "kill -TERM -4242",
    "kill",
    "kill -s",
    "pkill -P $$",
    "pkill -P $PPID -f cargo",
    "pkill -v -P 4242",
    "pkill -vP 4242",
    "pkill --inverse -P 4242",
    "pkill -P 1",
    "pkill -P 0 -f cargo",
    "pkill -P 4242,1",
    "pkill -q 3 -P 4242",
    "pkill --par 4242",
    "pkill -- -P 4242",
    "pkill cargo -P 4242",
    "pkill -f cargo -P 4242",
    "nohup pkill -f cargo",
    "timeout 5 killall cargo",
    "env pkill -f cargo",
    "bash -c 'pkill -f cargo'",
    "sh -c \"kill \\$(pgrep cargo)\"",
    "eval 'killall node'",
    "true && pkill -f cargo",
    "for p in $(pgrep cargo); do kill $p; done",
    "find /proc -name cargo -exec kill {} ;",
    "xargs -I{} kill {} < pids.txt",
    "xargs nohup kill",
    "xargs kill 12345",
    "pgrep -f name | xargs kill -9 12345",
    "xargs -n1 kill -TERM 12345 < pids.txt",
    "echo -v | xargs pkill -P 4242",
    "pgrep name | xargs sudo kill",
    "pgrep name | xargs env kill -9",
    "pgrep name | xargs nice kill",
    "pgrep name | xargs timeout 5 kill -TERM 12345",
    "pgrep name | xargs sudo -u nobody /bin/kill 12345",
    "pgrep name | xargs sudo --unknown kill 12345",
    "pgrep name | xargs env -S 'kill -9' 12345",
    "pgrep name | xargs sh -c 'kill \"$@\"' _",
    "pgrep name | xargs nohup nice -n 5 kill",
    "pgrep name | xargs stdbuf -o0 kill 123",
    "pgrep name | xargs stdbuf --output=L kill 123",
    "pgrep name | xargs ionice -c3 kill 123",
    "pgrep name | xargs env --unset=HOME kill 123",
    "pgrep name | xargs sudo --user=nobody kill 123",
    "pgrep name | xargs nice --adjustment 5 kill 123",
    "setsid pkill -f cargo",
    "watch 'pkill -f cargo'",
    "pgrep name | xargs sh -c 'kill 123'",
    "pgrep name | xargs sh -c 'nohup kill 123'",
    "pgrep name | xargs setsid kill 123",
    "pgrep name | xargs flock /tmp/build.lock kill 123",
    "pgrep name | xargs kill -0",
    "kill -0 -s 9 $pid",
    "kill -0 $pid",
    "kill -0 \"$pid\"",
    "kill -0 $!",
    "kill -s 0 ${pid}",
    "kill -0 -s KILL 12345",
    "kill -9 ${pid}",
    "kill -TERM $!",
];

#[cfg(test)]
pub(crate) const ALLOWED_FORMS: &[&str] = &[
    "kill 12345",
    "kill -9 12345",
    "kill -TERM 12345",
    "kill -SIGTERM 12345",
    "kill -s TERM 12345",
    "kill -s KILL 12345 23456",
    "kill -n 9 12345",
    "kill --signal TERM 12345",
    "kill -- 12345",
    "kill -l",
    "kill -l 9",
    "kill %1",
    "pkill -P 4242",
    "pkill -P 4242 -f cargo",
    "pkill -P 4242 cargo",
    "pkill -9 -P 4242",
    "pkill -TERM -P 4242,4343",
    "pkill -P4242",
    "pkill -fP 4242",
    "pkill --parent 4242",
    "pkill --parent=4242 cargo",
    "pgrep -f cargo",
    "pgrep -l node",
    "pidof cargo",
    "ps -axo pid,command",
    "echo 'pkill -f cargo is refused'",
    "git commit -m 'refuse killall'",
    "grep -n pkill crates/codeflow-core/src/security/process_kill.rs",
    "man pkill",
    "kill 12345 && echo ended",
    "xargs -n1 echo < pids.txt",
    "printf '%s\\n' notes.txt | xargs grep kill",
    "printf '%s\\n' notes.txt | xargs rg -l pkill",
    "printf '%s\\n' notes.txt | xargs git log --grep kill",
    "printf '%s\\n' notes.txt | xargs sudo -n grep killall",
    "printf '%s\\n' notes.txt | xargs stdbuf -oL grep kill",
    "printf '%s\\n' notes.txt | xargs env --ignore-environment grep kill",
    "printf '%s\\n' notes.txt | xargs timeout --signal=TERM 5 grep kill",
    "find . -name '*.log' -exec rm {} ;",
    "watch 'kill 12345'",
    "printf '%s\\n' notes.txt | xargs sh -c 'grep -c pkill \"$@\"' _",
    "kill -0 12345",
    "kill -0 -- $pid",
    "kill -0 -- \"$pid\"",
    "kill -0 -- ${pid}",
    "kill -0 -- $!",
    "kill -s 0 -- \"$PID\"",
    "kill -n 0 -- $pid",
    "kill -n0 12345",
    "kill --signal 0 -- $pid",
    "kill --signal=0 12345",
    "if kill -0 -- \"$pid\" 2>/dev/null; then echo up; fi",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_name_or_pattern_form_is_found() {
        for form in REFUSED_FORMS {
            assert!(process_kill(form).is_some(), "not found: {form}");
        }
    }

    #[test]
    fn literal_numbers_and_one_parents_children_are_not_found() {
        for form in ALLOWED_FORMS {
            assert_eq!(process_kill(form), None, "found: {form}");
        }
    }

    /// TSK-1830 review point 3: inline code is refused where the kill
    /// stands in a call that starts a program, or where such a call takes
    /// an argument the guard cannot read; text that only holds the word is
    /// no call.
    #[test]
    fn inline_code_is_judged_by_its_calls_that_start_a_program() {
        for code in [
            "import subprocess; subprocess.run(['pkill', '-f', 'cargo'])",
            "import os; os.system('pkill -f cargo')",
            "os.system('kill $(pgrep cargo)')",
            "from subprocess import run; run(['killall', 'node'])",
            "import subprocess as sp; sp.call(['pkill', 'x'])",
            "c = ['pkill', '-f', 'cargo']; import subprocess; subprocess.run(c)",
            "require('child_process').execSync('pkill -f cargo')",
            "system \"killall node\";",
            "print `pkill -f cargo`;",
            "puts %x(pkill -f cargo)",
            "cmd = 'pkill x'; os.system(cmd)",
            "import subprocess; subprocess.run(['skill', 'cargo'])",
            "import os; os.system('echo skill; pkill -f cargo')",
            "import subprocess; subprocess.run(['sh', '-c', 'killall node'])",
            "import subprocess; subprocess.run(f'pkill {name}', shell=True)",
            "import subprocess; subprocess.run(['kill -9 123 $(pgrep cargo)'], shell=True)",
            "import subprocess; subprocess.run(['pkill -f cargo'], shell=True)",
            "import subprocess; subprocess.run('pkill -f cargo', shell=True)",
            "import subprocess; subprocess.run(['pkill -f cargo'], shell=use_shell)",
        ] {
            assert!(inline_kill(code, false).is_some(), "not found: {code}");
        }
        for code in [
            "print('pkill is refused')",
            "print('use kill with xargs never')",
            "import os; os.kill(12345, 9)",
            "import subprocess; subprocess.run(['ls']); print('done')",
            "console.log('killall')",
            "import os; os.system('kill 12345')",
            "import subprocess; subprocess.run(['echo', 'skill'])",
            "import subprocess; subprocess.run(['echo', 'pkill', 'killall'], check=True)",
            "system(\"echo\", \"killall\");",
            "import subprocess; subprocess.run(['kill', '12345'])",
            "import subprocess; subprocess.run(['echo skill'], shell=True)",
            "import subprocess; subprocess.run(['kill 12345'], shell=True)",
        ] {
            assert_eq!(inline_kill(code, false), None, "found: {code}");
        }
    }

    /// TSK-1830 second read, point 1: a carried command that was read and
    /// kills nothing is allowed, even when a killer's name stands in it as a
    /// search text, a file name or a message; the raw text decides only a
    /// carrier that could not be read.
    #[test]
    fn a_carried_command_read_as_harmless_is_allowed() {
        for form in [
            "setsid grep -n pkill notes.txt",
            "setsid grep -rn killall docs",
            "unbuffer cat notes/killall",
            "setsid cat logs/pkill",
            "flock /tmp/build.lock echo 'pkill is refused here'",
            "flock /tmp/build.lock printf '%s\\n' 'do not use killall'",
            "watch 'grep -c killall notes.txt'",
            "find . -name '*.md' -exec grep -l pkill {} +",
        ] {
            assert_eq!(process_kill(form), None, "found: {form}");
        }
        for form in [
            "setsid killall node",
            "flock /tmp/build.lock pkill -f cargo",
            "unbuffer pkill -f cargo",
            "find . -exec killall {} +",
        ] {
            assert!(process_kill(form).is_some(), "not found: {form}");
        }
    }

    /// TSK-1830 second read, point 2: in a program that is not
    /// JavaScript, a call written inside a string literal or a `#` comment
    /// that starts a line, as documentation or a log line shows one, is
    /// text; the same call as code still refuses, and a `#` or `//` after
    /// code stays code.
    #[test]
    fn a_call_inside_a_string_or_a_comment_is_text() {
        for code in [
            "print(\"run os.system('pkill -f cargo') to end it\")",
            "log.info(\"subprocess.run(['killall', 'node']) failed\")",
            "import logging; logging.warning('never os.system(\"pkill -f cargo\")')",
            "\"\"\"Never call os.system(\"pkill -f cargo\") here.\"\"\"\nimport os",
            "'''Do not run os.system('killall node').'''\nprint(1)",
            "print 'system(\"killall node\")';",
            "# os.system('pkill -f cargo')\nprint('ok')",
            "import os\n    # os.system('killall node')\nprint(1)",
        ] {
            assert_eq!(inline_kill(code, false), None, "found: {code}");
        }
        for code in [
            "s = 'const let require('; n = 7 // 2; import os; os.system('pkill -f cargo')",
            "# const x\nn = 7 // 2; import os; os.system('pkill -f cargo')",
            "my $s = \"let it be\"; my $x = $a // 1; system(\"pkill -f cargo\");",
            "my $s = 'require('; $x = $y // system(\"killall node\");",
            "print('stop'); import os; os.system('pkill -f cargo')  # end it",
            "x = 1  # subprocess.run(['pkill', 'x'])",
            "$x =~ m# x#; system('pkill -f cargo');",
            "print(\"unclosed); import os; os.system('pkill -f cargo')",
            "# a note\nimport os; os.system('killall node')",
        ] {
            assert!(inline_kill(code, false).is_some(), "not found: {code}");
        }
    }

    /// TSK-1830 fourth read: a program that `node` or `deno` runs is judged
    /// by its words alone. It refuses when it names a word that starts a
    /// program and a command that ends processes by name, wherever these
    /// stand, a comment included; a comment or a log line alone, and a
    /// program that starts `git`, pass.
    #[test]
    fn a_javascript_program_is_judged_by_its_start_and_kill_words() {
        for code in [
            // Quotes inside a regular expression no longer hide the call.
            "const q = /'/; require('child_process').execSync('pkill -f cargo')",
            // A regular expression that holds `//`.
            "const r = /https?:\\/\\//; require('child_process').execSync('pkill -f cargo')",
            "if (/a//.test(s)) require('child_process').execSync('killall node')",
            // A comment beside a real start call.
            "const cp = require('child_process'); cp.execSync('ls'); // cp.execSync('pkill -f cargo')",
            "// note\nrequire('child_process').spawnSync('killall', ['node'])",
            "require('child_process').execFile('pkill', ['-f', 'cargo'])",
            "require('child_process').exec(`kill $(pgrep cargo)`)",
            "await Bun.$`pkill -f cargo`",
            "await $`killall node`",
            "require('child_process').fork('w.js'); /* skill */",
            // A literal call whose `kill` arguments end a process group or
            // are not literal numbers (fifth read).
            "require('child_process').execSync(\"kill -9 -1234\")",
            "require('child_process').execSync('kill -TERM $(cat pids.txt)')",
            // A literal list of arguments with a group number (sixth read).
            "require('child_process').spawnSync(\"kill\", [\"-9\", \"-1234\"])",
            // The target 0, the caller's whole group, and a low group
            // number in a literal list (seventh read).
            "require('child_process').spawnSync('kill', ['-9', '0'])",
            "require('child_process').execFileSync('kill', ['-TERM', '0'])",
            "require('child_process').spawnSync('kill', ['-9', '-5'])",
            "require('child_process').execFileSync('kill', ['-TERM', '-1'])",
        ] {
            assert!(inline_kill(code, true).is_some(), "not found: {code}");
        }
        for code in [
            // A comment alone, a log line and a template string.
            "// never pkill -f cargo here\nconsole.log('ok')",
            "console.log(`killall is refused`)",
            "const n = a / 2; // pkill note\nconsole.log(n)",
            // An ordinary program that starts git.
            "const { execSync } = require('child_process'); console.log(execSync('git status').toString())",
            "require('child_process').spawnSync('git', ['log', '-1'])",
            "process.kill(12345, 'SIGTERM')",
            "require('child_process').execSync('kill 12345')",
            "require('child_process').spawnSync('kill', ['-15', '12345'])",
            "require('child_process').spawnSync('kill', ['-0', '0'])",
            "require('child_process').spawnSync('kill', ['-0', '12345'])",
            "require('child_process').spawnSync('kill', ['-9', '12345'])",
        ] {
            assert_eq!(inline_kill(code, true), None, "found: {code}");
        }
    }

    /// TSK-1830 review point 1: the finding carries a fixed program name
    /// only, never a word the command wrote.
    #[test]
    fn the_finding_names_only_a_fixed_program() {
        let found = process_kill("pkill -f 'evil \u{1b}[31m text'").unwrap();
        assert_eq!(found.program, "pkill");
        let found = process_kill("kill $(pgrep -f 'evil text')").unwrap();
        assert_eq!(found.program, "kill");
    }
}
