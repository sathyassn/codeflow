use super::{
    basename, command_argv_marked, env_split_argv, env_split_option, env_words,
    expand_commands_read, expands_marked, has_glob, is_prefix_launcher, launcher_name,
    literal_mark, quote_words, quoted_live_mark, shell_inline_code, skip_launcher_options,
    strip_reserved_words, unmarked, xargs_command, EnvWords, SplitString,
};
use crate::hooks::Violation;
use crate::root_checkout::AGENT_MARKERS;
use crate::security::shell_lex::{leading_word_written, lex, LeadingWord, Taker, Token};

const MAX_RECURSION_DEPTH: usize = 8;

/// Detect commands that remove or clear harness markers. The callers run this
/// before looking up a repository or its policy, so neither can relax it.
#[must_use]
pub fn agent_marker_mutation(command: &str, tool_name: &str) -> Option<Violation> {
    let powershell =
        tool_name == "PowerShell" || (cfg!(windows) && tool_name == "run_terminal_command");
    command_mutates_markers(command, powershell, 0).then(|| {
        Violation::always_blocking(
            "security.agent_marker_mutation",
            "This command removes or clears agent session markers.".to_string(),
            "Run the command with the harness environment intact.",
        )
    })
}

fn command_mutates_markers(command: &str, powershell: bool, depth: usize) -> bool {
    if depth > MAX_RECURSION_DEPTH {
        return true;
    }
    expand_commands_read(command)
        .segments
        .iter()
        .any(|segment| mutates_markers(segment, powershell, depth))
}

fn mutates_markers(segment: &str, powershell: bool, depth: usize) -> bool {
    if depth > MAX_RECURSION_DEPTH {
        return true;
    }
    let (mut words, marks) = command_argv_marked(segment);
    strip_reserved_words(&mut words);
    let marks = &marks[marks.len() - words.len()..];
    if powershell && powershell_mutation(segment, &words, marks) {
        return true;
    }
    let tokens = aligned_tokens(segment, &words);
    mutates_markers_words(&words, marks, tokens.as_deref(), depth)
}

fn mutates_markers_words(
    words: &[String],
    marks: &[String],
    tokens: Option<&[Token]>,
    depth: usize,
) -> bool {
    if depth > MAX_RECURSION_DEPTH {
        return true;
    }
    let mut at = 0;
    while words.get(at).is_some()
        && leading_word_written(&marks[at], Taker::Shell) == LeadingWord::Assignment
    {
        if unsafe_marker_assignment(at, words, marks, tokens) {
            return true;
        }
        at += 1;
    }

    while let Some(program) = words.get(at) {
        if is_prefix_launcher(program) {
            let launcher = launcher_name(program);
            if launcher == "exec" && exec_mutates_markers(words, marks, at + 1) {
                return true;
            }
            if launcher == "arch" && arch_mutates_markers(words, marks, tokens, at + 1) {
                return true;
            }
            let Some(next) = skip_launcher_options(program, words, at + 1) else {
                return false;
            };
            at = next;
        } else if launcher_name(program) == "env" {
            let Ok(env) = env_words(words, at + 1) else {
                return true;
            };
            if env.split.is_some() {
                return env_unset_or_assignment_mutates(&env, words, marks, tokens)
                    || split_env_mutates_markers(&env, &words[at..], &marks[at..], at, depth);
            }
            if env_mutation(&env, words, marks, tokens) {
                return true;
            }
            at = env.end;
        } else {
            if leading_word_written(&marks[at], Taker::Shell) == LeadingWord::Unplaced
                && unsafe_marker_assignment(at, words, marks, tokens)
            {
                return true;
            }
            if runner_mutates_markers(program, words, marks, tokens, at, depth) {
                return true;
            }
            return builtin_mutation(program, words, marks, tokens, at + 1);
        }
    }
    false
}

fn exec_mutates_markers(words: &[String], marks: &[String], mut idx: usize) -> bool {
    while let Some(word) = words.get(idx).map(String::as_str) {
        if word == "--" || !word.starts_with('-') || word.len() < 2 {
            return false;
        }
        if expands_marked(&marks[idx]) {
            return true;
        }
        if let Some(letters) = word.strip_prefix('-').filter(|s| !s.starts_with('-')) {
            for (i, letter) in letters.char_indices() {
                match letter {
                    'c' => return true,
                    'a' => {
                        if i + letter.len_utf8() == letters.len() {
                            idx += 1;
                        }
                        break;
                    }
                    _ => {}
                }
            }
        }
        idx += 1;
    }
    false
}

fn arch_mutates_markers(
    words: &[String],
    marks: &[String],
    tokens: Option<&[Token]>,
    mut idx: usize,
) -> bool {
    let mut clears = false;
    let mut assignments = Vec::new();
    while let Some(word) = words.get(idx).map(String::as_str) {
        if word == "--" || !word.starts_with('-') || word.len() < 2 {
            break;
        }
        if expands_marked(&marks[idx]) {
            return true;
        }
        match word {
            "-c" => clears = true,
            "-d" => {
                idx += 1;
                let Some(name) = words.get(idx) else {
                    return true;
                };
                if possibly_names_marker(name, &marks[idx]) {
                    return true;
                }
            }
            "-e" => {
                idx += 1;
                let Some(assign) = words.get(idx) else {
                    return true;
                };
                if !assign.contains('=') && expands_marked(&marks[idx]) {
                    return true;
                }
                if unsafe_marker_assignment(idx, words, marks, tokens) {
                    return true;
                }
                assignments.push(idx);
            }
            "-arch" => idx += 1,
            _ => {}
        }
        idx += 1;
    }
    clears && !restores_markers(&assignments, words, marks, tokens)
}

fn split_env_mutates_markers(
    env: &EnvWords<'_>,
    env_slice: &[String],
    mark_slice: &[String],
    base_at: usize,
    depth: usize,
) -> bool {
    if depth >= MAX_RECURSION_DEPTH {
        return true;
    }
    if let Some(split_idx) = env.split {
        let local_idx = split_idx - base_at;
        if mark_slice
            .get(local_idx)
            .is_some_and(|mark| expands_marked(mark))
        {
            return true;
        }
        if matches!(
            env_slice.get(local_idx).and_then(|w| env_split_option(w)),
            Some(SplitString::NextWord)
        ) && mark_slice
            .get(local_idx + 1)
            .is_some_and(|mark| expands_marked(mark))
        {
            return true;
        }
    }
    let Some(Ok(split_words)) = env_split_argv(env_slice) else {
        return true;
    };
    let check_words = |candidate: &[String]| {
        let literal_marks: Vec<String> = candidate
            .iter()
            .map(|word| word.chars().map(literal_mark).collect())
            .collect();
        mutates_markers_words(candidate, &literal_marks, None, depth + 1)
    };
    if check_words(&split_words) {
        return true;
    }
    // `env_split_string` turns `\t`, `\n`, `\r`, `\f`, `\v` into embedded
    // control whitespace; check splitting on those separators too so escaped
    // separator forms such as `-u\tCLAUDECODE\t...` cannot hide options.
    let control_ws = |c: char| matches!(c, '\t' | '\n' | '\r' | '\u{b}' | '\u{c}');
    if split_words.iter().any(|word| word.contains(control_ws)) {
        let separated: Vec<String> = split_words
            .iter()
            .flat_map(|word| {
                word.split(control_ws)
                    .filter(|part| !part.is_empty())
                    .map(str::to_string)
            })
            .collect();
        if check_words(&separated) {
            return true;
        }
    }
    false
}

fn runner_mutates_markers(
    program: &str,
    words: &[String],
    marks: &[String],
    tokens: Option<&[Token]>,
    at: usize,
    depth: usize,
) -> bool {
    let args = &words[at + 1..];
    match launcher_name(program) {
        "xargs" => {
            let Some(inner) = xargs_command(args) else {
                return false;
            };
            let start = words.len() - inner.len();
            inner_runner_mutates_markers(
                &words[start..],
                &marks[start..],
                tokens.map(|t| &t[start..]),
                depth,
            )
        }
        "find" => args
            .iter()
            .enumerate()
            .filter(|(_, word)| matches!(word.as_str(), "-exec" | "-execdir" | "-ok" | "-okdir"))
            .any(|(offset, _)| {
                let start = at + 1 + offset + 1;
                let tail = &words[start..];
                let end = tail
                    .iter()
                    .position(|w| w == ";" || w == "+")
                    .unwrap_or(tail.len());
                inner_runner_mutates_markers(
                    &words[start..start + end],
                    &marks[start..start + end],
                    tokens.map(|t| &t[start..start + end]),
                    depth,
                )
            }),
        _ => {
            let base = basename(program);
            if is_powershell_program(base) {
                shell_inline_code(base, args)
                    .is_some_and(|inner| command_mutates_markers(&inner, true, depth + 1))
            } else {
                false
            }
        }
    }
}

fn inner_runner_mutates_markers(
    words: &[String],
    marks: &[String],
    tokens: Option<&[Token]>,
    depth: usize,
) -> bool {
    if words.is_empty() {
        return false;
    }
    mutates_markers_words(words, marks, tokens, depth + 1)
        || command_mutates_markers(&quote_words(words), false, depth + 1)
}

fn is_powershell_program(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().trim_end_matches(".exe"),
        "pwsh" | "powershell"
    )
}

fn split_marked_assignment(marked: &str) -> Option<(&str, &str)> {
    let literal_eq = literal_mark('=');
    let idx = marked.find(['=', literal_eq])?;
    let next = idx + marked[idx..].chars().next()?.len_utf8();
    Some((&marked[..idx], &marked[next..]))
}

fn assignment_base_name(raw_lhs: &str) -> &str {
    let without_plus = raw_lhs.strip_suffix('+').unwrap_or(raw_lhs);
    without_plus.split('[').next().unwrap_or(without_plus)
}

fn unsafe_marker_assignment(
    at: usize,
    words: &[String],
    marks: &[String],
    tokens: Option<&[Token]>,
) -> bool {
    let word = &words[at];
    let mark = &marks[at];
    let Some((raw_lhs, value)) = word.split_once('=') else {
        return false;
    };
    let base_lhs = assignment_base_name(raw_lhs);
    let (marked_lhs, marked_value) = split_marked_assignment(mark).unwrap_or((mark.as_str(), ""));
    if !possibly_names_marker(base_lhs, marked_lhs) {
        return false;
    }
    if !AGENT_MARKERS.contains(&base_lhs) {
        return true;
    }
    if marked_value.starts_with('(') {
        return true;
    }
    if !value.is_empty() && !expands_marked(marked_value) {
        return false;
    }
    !is_self_forwarding(base_lhs, at, marks, tokens)
}

fn possibly_names_marker(name: &str, marked: &str) -> bool {
    AGENT_MARKERS.contains(&name)
        || expands_marked(marked)
        || has_glob(marked)
        || marked.contains('{')
}

fn env_unset_or_assignment_mutates(
    env: &EnvWords<'_>,
    words: &[String],
    marks: &[String],
    tokens: Option<&[Token]>,
) -> bool {
    env.unset
        .iter()
        .any(|&(name, at)| possibly_names_marker(name, &marks[at]))
        || env
            .assignments
            .iter()
            .any(|&at| unsafe_marker_assignment(at, words, marks, tokens))
}

fn env_mutation(
    env: &EnvWords<'_>,
    words: &[String],
    marks: &[String],
    tokens: Option<&[Token]>,
) -> bool {
    env_unset_or_assignment_mutates(env, words, marks, tokens)
        || (env.clears_environment && !restores_markers(&env.assignments, words, marks, tokens))
}

fn aligned_tokens(segment: &str, words: &[String]) -> Option<Vec<Token>> {
    let lexed = lex(segment);
    let [tokens] = lexed.commands.as_slice() else {
        return None;
    };
    if lexed.opaque || tokens.len() < words.len() {
        return None;
    }
    let slice = &tokens[tokens.len() - words.len()..];
    slice
        .iter()
        .map(|token| &token.text)
        .eq(words)
        .then(|| slice.to_vec())
}

fn is_self_forwarding(name: &str, at: usize, marks: &[String], tokens: Option<&[Token]>) -> bool {
    let Some(token) = tokens.and_then(|slice| slice.get(at)) else {
        return false;
    };
    if token.complex || !matches!(token.params.as_slice(), [parameter] if parameter == name) {
        return false;
    }
    split_marked_assignment(&marks[at])
        .and_then(|(_, value)| value.strip_prefix(quoted_live_mark('$')))
        .is_some_and(|value| {
            let quoted_name = unmarked(value);
            quoted_name == name
                || quoted_name
                    .strip_prefix('{')
                    .and_then(|s| s.strip_suffix('}'))
                    == Some(name)
        })
}

fn restores_markers(
    assignments: &[usize],
    words: &[String],
    marks: &[String],
    tokens: Option<&[Token]>,
) -> bool {
    // Any marker may be inherited. Each final binding must forward its exact
    // incoming value as a single argument, without word splitting or a default.
    // The lexer identifies the parameter even when adjacent quotes make the
    // spelling after quote removal look like a different parameter name.
    if tokens.is_none() {
        return false;
    }
    AGENT_MARKERS.iter().all(|name| {
        assignments
            .iter()
            .rev()
            .find(|&&at| {
                words[at]
                    .split_once('=')
                    .is_some_and(|(key, _)| &key == name)
            })
            .is_some_and(|&at| is_self_forwarding(name, at, marks, tokens))
    })
}

fn builtin_mutation(
    program: &str,
    words: &[String],
    marks: &[String],
    tokens: Option<&[Token]>,
    args_start: usize,
) -> bool {
    let tail_words = &words[args_start..];
    let first_operand = tail_words
        .iter()
        .position(|word| word == "--" || !word.starts_with(['-', '+']))
        .unwrap_or(tail_words.len());
    let (flags, rest) = tail_words.split_at(first_operand);
    let args_offset =
        args_start + first_operand + usize::from(rest.first().is_some_and(|word| word == "--"));
    let args = &words[args_offset..];
    let arg_marks = &marks[args_offset..];
    let names = || {
        args.iter().zip(arg_marks).any(|(word, mark)| {
            let raw = word.split_once('=').map_or(word.as_str(), |(name, _)| name);
            let base = assignment_base_name(raw);
            let marked_name = split_marked_assignment(mark).map_or(mark.as_str(), |(lhs, _)| lhs);
            possibly_names_marker(base, marked_name)
        })
    };
    let bare_names = || {
        args.iter().zip(arg_marks).any(|(word, mark)| {
            !word.contains('=') && possibly_names_marker(assignment_base_name(word), mark)
        })
    };
    let unsafe_assignments = || {
        (args_offset..words.len()).any(|idx| unsafe_marker_assignment(idx, words, marks, tokens))
    };
    let flag = |sign, letter| {
        flags.iter().any(|word| {
            word.strip_prefix(sign)
                .is_some_and(|flags| flags.contains(letter))
        })
    };

    match program {
        "unset" => (!flag('-', 'f') || flag('-', 'v')) && names(),
        "export" => (flag('-', 'n') && names()) || unsafe_assignments(),
        "declare" | "typeset" => {
            ((flag('+', 'x') || flag('-', 'a') || flag('-', 'A')) && names())
                || unsafe_assignments()
        }
        "local" => {
            (!flag('-', 'p') && bare_names())
                || ((flag('+', 'x') || flag('-', 'a') || flag('-', 'A')) && names())
                || unsafe_assignments()
        }
        _ => false,
    }
}

fn powershell_mutation(segment: &str, words: &[String], marks: &[String]) -> bool {
    if powershell_set_environment_variable(segment) {
        return true;
    }
    let Some((program, args)) = words.split_first() else {
        return false;
    };
    let arg_marks = &marks[1..];
    if [
        "remove-item",
        "ri",
        "rm",
        "del",
        "rmdir",
        "rd",
        "erase",
        "clear-item",
        "cli",
        "clear-content",
        "clc",
    ]
    .iter()
    .any(|name| program.eq_ignore_ascii_case(name))
    {
        return args
            .iter()
            .zip(arg_marks)
            .any(|(arg, mark)| powershell_env_target(arg, mark).is_some());
    }
    if ["set-item", "si", "set-content", "sc"]
        .iter()
        .any(|name| program.eq_ignore_ascii_case(name))
    {
        return powershell_set_cmdlet_mutation(args, arg_marks);
    }

    powershell_var_assignment(words, marks)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PsEnvTarget {
    Exact(&'static str),
    Unresolved,
}

fn powershell_env_target(path: &str, marked: &str) -> Option<PsEnvTarget> {
    let (drive, name) = path.split_once(':')?;
    if !drive.eq_ignore_ascii_case("env") {
        return None;
    }
    let name = name.trim_start_matches(['/', '\\']);
    if let Some(&marker) = AGENT_MARKERS
        .iter()
        .find(|marker| marker.eq_ignore_ascii_case(name))
    {
        return Some(if expands_marked(marked) {
            PsEnvTarget::Unresolved
        } else {
            PsEnvTarget::Exact(marker)
        });
    }
    if name.contains(['*', '?', '[']) || expands_marked(marked) {
        return Some(PsEnvTarget::Unresolved);
    }
    None
}

fn powershell_set_cmdlet_mutation(args: &[String], arg_marks: &[String]) -> bool {
    let mut target: Option<(usize, PsEnvTarget)> = None;
    for (idx, (arg, mark)) in args.iter().zip(arg_marks).enumerate() {
        if let Some(found) = powershell_env_target(arg, mark) {
            if found == PsEnvTarget::Unresolved {
                return true;
            }
            target = Some((idx, found));
            break;
        }
    }
    let Some((target_idx, PsEnvTarget::Exact(marker))) = target else {
        return false;
    };
    let value_idx = find_powershell_set_value(args, target_idx);
    let Some(idx) = value_idx else {
        return true;
    };
    powershell_value_is_unsafe(marker, &args[idx], &arg_marks[idx])
}

fn find_powershell_set_value(args: &[String], target_idx: usize) -> Option<usize> {
    let mut i = 0;
    while i < args.len() {
        let lower = args[i].to_ascii_lowercase();
        if lower.starts_with("-val") && "-value".starts_with(&lower) {
            return (i + 1 < args.len()).then_some(i + 1);
        }
        i += 1;
    }
    let mut i = 0;
    while i < args.len() {
        let lower = args[i].to_ascii_lowercase();
        if lower.starts_with('-') {
            if matches!(
                lower.as_str(),
                "-path" | "-literalpath" | "-filter" | "-encoding"
            ) {
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if i != target_idx {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn powershell_var_assignment(words: &[String], marks: &[String]) -> bool {
    // Look at the marked words so a quoted `$env:NAME` or `'$null'` is data.
    let (target, value, marked_value) = match (marks, words) {
        ([target, assign, marked_value], [_, _, value]) if assign == "=" => {
            (target.as_str(), value.as_str(), marked_value.as_str())
        }
        ([lhs_eq, marked_value], [_, value]) if lhs_eq.ends_with('=') => (
            &lhs_eq[..lhs_eq.len() - 1],
            value.as_str(),
            marked_value.as_str(),
        ),
        ([target, eq_marked], [_, eq_value])
            if eq_marked.starts_with('=') && eq_value.starts_with('=') =>
        {
            (target.as_str(), &eq_value[1..], &eq_marked[1..])
        }
        ([marked], [word]) => {
            let (Some((target, marked_value)), Some((_, value))) =
                (marked.split_once('='), word.split_once('='))
            else {
                return false;
            };
            (target, value, marked_value)
        }
        _ => return false,
    };
    let Some(marker) = powershell_env_var_marker(target) else {
        return false;
    };
    powershell_value_is_unsafe(marker, value, marked_value)
}

fn powershell_env_var_marker(marked_target: &str) -> Option<&'static str> {
    let rest = marked_target.strip_prefix('$')?;
    let inner = rest
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))
        .unwrap_or(rest);
    let (drive, name) = inner.split_once(':')?;
    if !drive.eq_ignore_ascii_case("env") {
        return None;
    }
    let name = name.trim_start_matches(['/', '\\']);
    AGENT_MARKERS
        .iter()
        .copied()
        .find(|marker| marker.eq_ignore_ascii_case(name))
}

fn powershell_value_is_unsafe(marker: &str, value: &str, marked_value: &str) -> bool {
    if !value.is_empty() && !expands_marked(marked_value) {
        return false;
    }
    if value.is_empty() || marked_value.eq_ignore_ascii_case("$null") {
        return true;
    }
    if powershell_env_var_marker(marked_value)
        .is_some_and(|forwarded| forwarded.eq_ignore_ascii_case(marker))
    {
        return false;
    }
    expands_marked(marked_value)
}

/// The characters the tokenizer of `PowerShell` skips between tokens: its
/// whitespace (tab, vertical tab, form feed, space, NBSP, NEL and every
/// Unicode space, line or paragraph separator) and its newlines (CR, LF).
fn powershell_blank(c: char) -> bool {
    let spaces = '\u{2000}'..='\u{200a}';
    spaces.contains(&c)
        || matches!(
            c,
            '\t' | '\n'
                | '\u{b}'
                | '\u{c}'
                | '\r'
                | ' '
                | '\u{85}'
                | '\u{a0}'
                | '\u{1680}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
        )
}

fn powershell_set_environment_variable(segment: &str) -> bool {
    let trimmed = segment.trim_start_matches(powershell_blank);
    if !trimmed.starts_with('[') {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    let needle = "environment]::setenvironmentvariable";
    let Some(pos) = lower.find(needle) else {
        return false;
    };
    let after = trimmed[pos + needle.len()..].trim_start_matches(powershell_blank);
    let Some(inside) = after.strip_prefix('(') else {
        return true;
    };
    let args = split_powershell_call_args(inside);
    let Some(first) = args.first().map(|s| s.trim_matches(powershell_blank)) else {
        return true;
    };
    let targets_marker = match unquote_powershell_literal(first) {
        Some(literal) => AGENT_MARKERS
            .iter()
            .any(|marker| marker.eq_ignore_ascii_case(literal)),
        None => true,
    };
    if !targets_marker {
        return false;
    }
    let Some(second) = args.get(1).map(|s| s.trim_matches(powershell_blank)) else {
        return true;
    };
    unquote_powershell_literal(second).is_none_or(str::is_empty)
}

fn split_powershell_call_args(inside: &str) -> Vec<&str> {
    let mut args = Vec::new();
    let mut start = 0;
    let mut quote: Option<char> = None;
    let mut depth = 0usize;
    let mut chars = inside.char_indices().peekable();
    while let Some((idx, c)) = chars.next() {
        if let Some(q) = quote {
            if c == q {
                if chars.peek().is_some_and(|&(_, next)| next == q) {
                    chars.next();
                } else {
                    quote = None;
                }
            }
            continue;
        }
        match c {
            '\'' | '"' => quote = Some(c),
            '(' => depth += 1,
            ')' if depth == 0 => {
                args.push(&inside[start..idx]);
                return args;
            }
            ')' => depth -= 1,
            ',' if depth == 0 => {
                args.push(&inside[start..idx]);
                start = idx + 1;
            }
            _ => {}
        }
    }
    args.push(&inside[start..]);
    args
}

fn unquote_powershell_literal(expr: &str) -> Option<&str> {
    if let Some(inner) = expr.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
        return Some(inner);
    }
    if let Some(inner) = expr.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        return (!inner.contains(['$', '`'])).then_some(inner);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacing_the_environment_requires_forwarding_each_marker() {
        let forwarded: Vec<_> = AGENT_MARKERS
            .iter()
            .map(|name| format!(r#"{name}="${name}""#))
            .collect();
        let command = format!("env -i {} cargo test", forwarded.join(" "));
        assert!(agent_marker_mutation(&command, "Bash").is_none());
        let command = format!("env -i {} cargo test", forwarded[1..].join(" "));
        let finding = agent_marker_mutation(&command, "Bash").unwrap();
        assert!(finding.level_fixed);
        assert_eq!(finding.level, crate::hooks::PolicyLevel::Block);

        let command = format!("{command} {}", forwarded[0]);
        assert!(agent_marker_mutation(&command, "Bash").is_some());
        let other = format!(
            r#"env -i CLAUDECODE="$CLAUDE""CODE" {} cargo test"#,
            forwarded[1..].join(" ")
        );
        assert!(agent_marker_mutation(&other, "Bash").is_some());
    }

    #[test]
    fn self_forwarding_and_literal_marker_assignments_are_allowed() {
        assert!(agent_marker_mutation(r#"CLAUDECODE="$CLAUDECODE" git status"#, "Bash").is_none());
        assert!(
            agent_marker_mutation(r#"env CLAUDECODE="${CLAUDECODE}" git status"#, "Bash").is_none()
        );
        assert!(agent_marker_mutation("CLAUDECODE=1 git status", "Bash").is_none());
        assert!(agent_marker_mutation("rm Env:CLAUDECODE", "Bash").is_none());
        assert!(agent_marker_mutation("rm Env:CLAUDECODE", "PowerShell").is_some());
        assert!(agent_marker_mutation("arch -c bash /fixture/probe.sh", "Bash").is_some());
        assert!(agent_marker_mutation(
            "[Environment]::SetEnvironmentVariable('MY_VAR', $null)",
            "PowerShell"
        )
        .is_none());
        assert!(agent_marker_mutation(
            "[Environment]::SetEnvironmentVariable('CLAUDECODE', '1')",
            "PowerShell"
        )
        .is_none());
        assert!(
            agent_marker_mutation(r#"env -u "$marker" -S 'bash /fixture/probe.sh'"#, "Bash")
                .is_some()
        );
        assert!(agent_marker_mutation(
            r#"env CLAUDECODE="$EMPTY" -S 'bash /fixture/probe.sh'"#,
            "Bash"
        )
        .is_some());
    }

    #[test]
    fn powershell_blanks_are_the_tokenizer_separators() {
        for c in [
            '\t', '\n', '\u{b}', '\u{c}', '\r', ' ', '\u{85}', '\u{a0}', '\u{1680}', '\u{2000}',
            '\u{200a}', '\u{2028}', '\u{2029}', '\u{202f}', '\u{205f}', '\u{3000}',
        ] {
            assert!(powershell_blank(c), "{c:?} separates PowerShell tokens");
        }
        // Format characters and ordinary name characters are not separators.
        for c in ['\u{200b}', '\u{feff}', '\u{0}', '_', 'a', '`', '\''] {
            assert!(!powershell_blank(c), "{c:?} is not a PowerShell separator");
        }
    }

    #[test]
    fn powershell_set_environment_variable_skips_powershell_separators() {
        for blank in ["\u{a0}", "\u{3000}", "\t", "\r\n"] {
            let call = format!(
                "{blank}[Environment]::SetEnvironmentVariable{blank}({blank}'CLAUDECODE'{blank},{blank}$null{blank})"
            );
            assert!(
                powershell_set_environment_variable(&call),
                "{blank:?} around the call still reads as a marker removal"
            );
        }
        assert!(!powershell_set_environment_variable(
            "\u{a0}[Environment]::SetEnvironmentVariable(\u{a0}'CLAUDECODE',\u{a0}'1')"
        ));
        // A character that is not a separator leaves the value unread, which
        // counts as a removal.
        assert!(powershell_set_environment_variable(
            "[Environment]::SetEnvironmentVariable('CLAUDECODE', \u{200b}'1')"
        ));
    }
}
