use super::{
    command_argv_marked, env_words, expand_shell_commands, expands_marked, has_glob,
    is_prefix_launcher, launcher_name, quoted_live_mark, skip_launcher_options,
    strip_reserved_words, unmarked, EnvWords,
};
use crate::hooks::Violation;
use crate::root_checkout::AGENT_MARKERS;
use crate::security::shell_lex::{leading_word_written, lex, LeadingWord, Taker};

/// Detect commands that remove or clear harness markers. The callers run this
/// before looking up a repository or its policy, so neither can relax it.
#[must_use]
pub fn agent_marker_mutation(command: &str, tool_name: &str) -> Option<Violation> {
    let powershell =
        tool_name == "PowerShell" || (cfg!(windows) && tool_name == "run_terminal_command");
    expand_shell_commands(command)
        .segments
        .iter()
        .any(|segment| mutates_markers(segment, powershell))
        .then(|| {
            Violation::always_blocking(
                "security.agent_marker_mutation",
                "This command removes or clears agent session markers.".to_string(),
                "Run the command with the harness environment intact.",
            )
        })
}

fn mutates_markers(segment: &str, powershell: bool) -> bool {
    let (mut words, marks) = command_argv_marked(segment);
    strip_reserved_words(&mut words);
    let marks = &marks[marks.len() - words.len()..];
    if powershell && powershell_mutation(&words, marks) {
        return true;
    }

    let mut at = 0;
    while words.get(at).is_some()
        && leading_word_written(&marks[at], Taker::Shell) == LeadingWord::Assignment
    {
        if empty_marker_assignment(&words[at]) {
            return true;
        }
        at += 1;
    }

    while let Some(program) = words.get(at) {
        if is_prefix_launcher(program) {
            let Some(next) = skip_launcher_options(program, &words, at + 1) else {
                return false;
            };
            at = next;
        } else if launcher_name(program) == "env" {
            let Ok(env) = env_words(&words, at + 1) else {
                return false;
            };
            if env_mutation(&env, &words, marks, segment) {
                return true;
            }
            at = env.end;
        } else {
            return builtin_mutation(program, &words[at + 1..], &marks[at + 1..]);
        }
    }
    false
}

fn empty_marker_assignment(word: &str) -> bool {
    word.strip_suffix('=')
        .is_some_and(|name| AGENT_MARKERS.contains(&name))
}

fn possibly_names_marker(name: &str, marked: &str) -> bool {
    AGENT_MARKERS.contains(&name)
        || expands_marked(marked)
        || has_glob(marked)
        || marked.contains('{')
}

fn env_mutation(env: &EnvWords<'_>, words: &[String], marks: &[String], segment: &str) -> bool {
    env.unset
        .iter()
        .any(|&(name, at)| possibly_names_marker(name, &marks[at]))
        || env
            .assignments
            .iter()
            .any(|&at| empty_marker_assignment(&words[at]))
        || (env.clears_environment && !restores_markers(env, words, marks, segment))
}

fn restores_markers(env: &EnvWords<'_>, words: &[String], marks: &[String], segment: &str) -> bool {
    // Any marker may be inherited. Each final binding must forward its exact
    // incoming value as a single argument, without word splitting or a default.
    // The lexer identifies the parameter even when adjacent quotes make the
    // spelling after quote removal look like a different parameter name.
    let lexed = lex(segment);
    let [tokens] = lexed.commands.as_slice() else {
        return false;
    };
    if lexed.opaque || tokens.len() < words.len() {
        return false;
    }
    let tokens = &tokens[tokens.len() - words.len()..];
    if !tokens.iter().map(|token| &token.text).eq(words) {
        return false;
    }
    AGENT_MARKERS.iter().all(|name| {
        env.assignments
            .iter()
            .rev()
            .find(|&&at| {
                words[at]
                    .split_once('=')
                    .is_some_and(|(key, _)| &key == name)
            })
            .filter(|&&at| {
                let token = &tokens[at];
                !token.complex && matches!(token.params.as_slice(), [parameter] if parameter == *name)
            })
            .and_then(|&at| marks[at].split_once('='))
            .and_then(|(_, value)| value.strip_prefix(quoted_live_mark('$')))
            .is_some_and(|value| {
                let quoted_name = unmarked(value);
                quoted_name == *name
                    || quoted_name.strip_prefix('{').and_then(|s| s.strip_suffix('}'))
                        == Some(*name)
            })
    })
}

fn builtin_mutation(program: &str, words: &[String], marks: &[String]) -> bool {
    let first_operand = words
        .iter()
        .position(|word| word == "--" || !word.starts_with(['-', '+']))
        .unwrap_or(words.len());
    let (flags, args) = words.split_at(first_operand);
    let args_offset = first_operand + usize::from(args.first().is_some_and(|word| word == "--"));
    let args = &words[args_offset..];
    let names = || {
        args.iter()
            .zip(&marks[args_offset..])
            .any(|(word, mark)| {
                let name = word.split_once('=').map_or(word.as_str(), |(name, _)| {
                    name.strip_suffix('+').unwrap_or(name)
                });
                possibly_names_marker(name, mark)
            })
    };
    let flag = |sign, letter| {
        flags.iter().any(|word| {
            word.strip_prefix(sign)
                .is_some_and(|flags| flags.contains(letter))
        })
    };

    match program {
        "unset" => (!flag('-', 'f') || flag('-', 'v')) && names(),
        "export" => (flag('-', 'n') && names()) || args.iter().any(|s| empty_marker_assignment(s)),
        "declare" | "typeset" => {
            (flag('+', 'x') && names()) || args.iter().any(|s| empty_marker_assignment(s))
        }
        _ => false,
    }
}

fn powershell_mutation(words: &[String], marks: &[String]) -> bool {
    let Some((program, args)) = words.split_first() else {
        return false;
    };
    let env_marker = |path: &str| {
        path.split_once(':').is_some_and(|(drive, name)| {
            let name = name.trim_start_matches(['/', '\\']);
            drive.eq_ignore_ascii_case("env")
                && AGENT_MARKERS.iter().any(|marker| marker.eq_ignore_ascii_case(name))
        })
    };
    if ["remove-item", "del", "clear-item"]
        .iter()
        .any(|name| program.eq_ignore_ascii_case(name))
    {
        return args.iter().any(|arg| env_marker(arg));
    }

    // Look at the marked words so a quoted `$env:NAME` or `'$null'` is data.
    let (target, value, marked_value) = match (marks, words) {
        ([target, assign, marked_value], [_, _, value]) if assign == "=" => {
            (target.as_str(), value.as_str(), marked_value.as_str())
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
    target.strip_prefix('$').is_some_and(env_marker)
        && (value.is_empty() || marked_value.eq_ignore_ascii_case("$null"))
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

        let command = format!(r#"{command} {}"#, forwarded[0]);
        assert!(agent_marker_mutation(&command, "Bash").is_some());
        let other = format!(r#"env -i CLAUDECODE="$CLAUDE""CODE" {} cargo test"#, forwarded[1..].join(" "));
        assert!(agent_marker_mutation(&other, "Bash").is_some());
    }
}
