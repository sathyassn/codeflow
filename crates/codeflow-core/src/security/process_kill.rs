//! Commands that end programs by name or pattern (TSK-1830).
//!
//! Several sessions often run under one account on one machine. `pkill`,
//! `killall`, and `kill` given the numbers `pgrep`, `pidof` or `xargs`
//! produce select processes by name or pattern, so one such command can end
//! the builds, test runs, harness sessions and seats of every other session
//! of that account. This classifier finds such a command so exec-guard can
//! refuse it at the level of `security.process_kill` (default `block`).
//!
//! Two forms stay allowed, because each names one process the session can
//! know it started:
//! - `kill` whose every operand is a literal process number (`kill 12345`,
//!   `kill -9 12345`, `kill -s TERM 12345`) or a job of the shell (`%1`);
//! - `pkill -P <pid>`: only the children of one named process, the number
//!   written literally, never with `-v` (which inverts the match) and never
//!   the parent `0` or `1`, whose children are every orphaned program.
//!
//! Each simple command is read the way git-guard reads it
//! ([`simple_commands`]: control-structure bodies, groups, substitutions,
//! `bash -c` and `eval` strings and the launcher walk through `env`,
//! `nohup`, `timeout`, `xargs`, `find -exec` and the rest). A form the guard
//! cannot read for certain is reported, never guessed at: a `kill` operand
//! from a variable or a substitution, a `kill` that takes its numbers from
//! its input, an option this grammar does not list. A line whose commands
//! cannot all be resolved is judged on its raw text ([`raw_kill`]), as are
//! the bodies of inline interpreter programs.

use crate::hooks::git_guard::{launcher_commands, program_name, simple_commands, COMMAND_CARRIERS};

/// A command that ends programs by name or pattern.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessKill {
    /// The command as the guard read it, such as `pkill -f cargo`.
    pub form: String,
    /// Why it is refused, as a short clause.
    pub why: &'static str,
    /// `false` when the line could not be fully read and its raw text
    /// names the command.
    pub parsed: bool,
}

/// The programs that select processes only by name or pattern.
const BY_NAME: &[&str] = &["pkill", "killall", "killall5", "skill"];

/// The programs whose output names processes by pattern.
const PRODUCERS: &[&str] = &["pgrep", "pidof", "xargs"];

/// The first command in `command` that ends programs by name or pattern.
#[must_use]
pub fn process_kill(command: &str) -> Option<ProcessKill> {
    find(command, 0)
}

/// How deep carried commands are read before the raw text decides.
const DEPTH: usize = 4;

fn find(command: &str, depth: usize) -> Option<ProcessKill> {
    if depth > DEPTH {
        return raw_kill(command);
    }
    let mut unresolved = false;
    for simple in simple_commands(command) {
        unresolved |= simple.guessed;
        let Some(program) = simple.words.first() else {
            unresolved = true;
            continue;
        };
        if program.contains(['$', '`']) || program.chars().any(char::is_control) {
            unresolved = true;
            continue;
        }
        let name = program_name(program);
        if let Some(why) = judge(name, &simple.words[1..]) {
            return Some(ProcessKill {
                form: shown(&simple.words),
                why,
                parsed: !simple.guessed,
            });
        }
        if let Some(found) = carried(name, &simple.words, depth) {
            return Some(found);
        }
    }
    if unresolved {
        raw_kill(command)
    } else {
        None
    }
}

/// The raw-text reading of a line or program body the guard cannot read
/// command by command: it names `pkill`, `killall`, `killall5` or `skill`,
/// or names `kill` together with `pgrep`, `pidof` or `xargs`. A word inside
/// a quoted message counts too, which can over-flag an unusual line; the
/// message says the line was not fully read.
#[must_use]
pub fn raw_kill(text: &str) -> Option<ProcessKill> {
    let words: Vec<&str> = text
        .split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '/' | '-')))
        .filter(|word| !word.is_empty())
        .map(|word| word.rsplit('/').next().unwrap_or(word))
        .collect();
    if let Some(name) = words.iter().find(|word| BY_NAME.contains(word)) {
        return Some(ProcessKill {
            form: (*name).to_string(),
            why: "it selects processes by name or pattern",
            parsed: false,
        });
    }
    let producer = words.iter().find(|word| PRODUCERS.contains(word));
    match producer {
        Some(producer) if words.contains(&"kill") => Some(ProcessKill {
            form: format!("kill … {producer}"),
            why: "its process numbers come from a search by name or pattern",
            parsed: false,
        }),
        _ => None,
    }
}

/// A kill among the commands a carrier runs: `xargs`, `find -exec` and
/// the other carriers git-guard reads ([`COMMAND_CARRIERS`]). Each carried
/// command is read again as a line, so its own launchers are walked; one
/// the carrier's grammar cannot place is judged on the raw text of the
/// whole carrier command, in which `xargs` counts as a producer.
fn carried(name: &str, words: &[String], depth: usize) -> Option<ProcessKill> {
    let args = &words[1..];
    let whole = || raw_kill(&words.join(" "));
    match name {
        "xargs" => match crate::security::outward::skip_launcher_options_exact("xargs", args) {
            Some(from) if from < args.len() => find(&quoted(&args[from..]), depth + 1),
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
                    if let Some(found) = find(&quoted(&args[at + 1..end]), depth + 1) {
                        return Some(found);
                    }
                    at = end;
                }
                at += 1;
            }
            None
        }
        _ if COMMAND_CARRIERS.contains(&name) => launcher_commands(name, args)
            .iter()
            .find_map(|text| find(text, depth + 1))
            .or_else(whole),
        _ => None,
    }
}

/// Words as one shell line that gives them back unchanged.
fn quoted(words: &[String]) -> String {
    words
        .iter()
        .map(|word| format!("'{}'", word.replace('\'', "'\\''")))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Why one simple command is refused, or `None` when it is allowed or is
/// no process kill.
fn judge(name: &str, args: &[String]) -> Option<&'static str> {
    match name {
        "pkill" if pkill_children_only(args) => None,
        "pkill" | "killall" | "killall5" | "skill" => {
            Some("it selects processes by name or pattern")
        }
        "kill" => kill_literal(args).err(),
        _ => None,
    }
}

/// The command as the message shows it, its words joined and cut short.
fn shown(words: &[String]) -> String {
    let joined = crate::hooks::git_guard::shown_word(&words.join(" "));
    let mut out: String = joined.chars().take(120).collect();
    if out.len() < joined.len() {
        out.push('…');
    }
    out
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
    if args.get(at).is_some_and(|word| word == "--") {
        at += 1;
    }
    let operands = args.get(at..).unwrap_or_default();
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
    "setsid pkill -f cargo",
    "watch 'pkill -f cargo'",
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
    "find . -name '*.log' -exec rm {} ;",
    "watch 'kill 12345'",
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

    #[test]
    fn interpreter_text_naming_a_kill_by_name_is_found_raw() {
        assert!(raw_kill("import subprocess; subprocess.run(['pkill', '-f', 'cargo'])").is_some());
        assert!(raw_kill("os.system('kill $(pgrep cargo)')").is_some());
        assert_eq!(raw_kill("import os; os.kill(12345, 9)"), None);
        assert_eq!(raw_kill("print('skilled')"), None);
    }
}
