//! Conservative literal inspection inside interpreter code, never ordinary
//! data, and of the arguments an interpreter is given (TSK-302).
use super::pattern::{match_extended_glob, GlobMatch};
use super::search_pattern::CommandLine;
use super::{actions, outward};
use crate::hooks::{PolicyLevel, SecuritySection, Violation};
use std::path::{Path, PathBuf};

mod git_reads;
pub(crate) mod git_repository;
mod git_staging;

/// [`evaluate_ruled`] under the baseline rule alone.
#[cfg(test)]
pub(crate) fn evaluate(
    command: &str,
    levels: &SecuritySection,
    integrity: PolicyLevel,
    cwd: &Path,
    root: &Path,
    home: Option<&Path>,
) -> Vec<Violation> {
    evaluate_ruled(command, levels, integrity, cwd, root, home, None)
}

/// Judge interpreter code and arguments. `strict` is `Some(trigger)` in
/// the tightened outcome of TSK-397 design D, which adds the strict
/// branch's argument rule to the baseline's.
pub(crate) fn evaluate_ruled(
    command: &str,
    levels: &SecuritySection,
    integrity: PolicyLevel,
    cwd: &Path,
    root: &Path,
    home: Option<&Path>,
    strict: Option<&str>,
) -> Vec<Violation> {
    let _scope = crate::hooks::edit_guard::RepoFactsScope::enter();
    // A rooted Windows home without a drive inherits the caller's drive.
    // Keep absolute homes unchanged so kernel link/parent semantics survive.
    let resolved_home = home.map(|home| {
        let home = if cfg!(windows) && home.has_root() && !home.is_absolute() {
            cwd.join(home)
        } else {
            home.to_path_buf()
        };
        // The original spelling remains available when no mapping exists;
        // using it as an operand still takes guard_path's refusal below.
        crate::portable_path::guard_path(&home).unwrap_or(home)
    });
    let home = resolved_home.as_deref();
    let session_dir = crate::portable_path::guard_path(cwd).ok();
    let _shares = TrustedShares::enter(&[home, session_dir.as_deref()]);
    // Position-scoped arguments carry more precise provenance than the broad
    // literal scan below. Keep their finding first when both name one path.
    let mut violations = super::arguments::evaluate(command, integrity, cwd, root, home, strict);
    violations.extend(secret_reads(command, levels, cwd, home));
    let visible = if command.contains("<<") {
        super::composed::paths::execution_text(command, cwd, home)
    } else {
        command.to_owned()
    };
    let languages = code_languages(command, &visible, cwd, home);
    let mut codes: Vec<String> = languages.keys().cloned().collect();
    codes.sort();
    for code in codes {
        let fields = languages
            .get(&code)
            .copied()
            .flatten()
            .map(|language| field_accesses(&code, language))
            .unwrap_or_default();
        if code == "__unresolved_shell_code" && levels.secret_reads.is_active() {
            violations.push(Violation::new(
                "security.secret_reads",
                levels.secret_reads,
                crate::hooks::copied_run::UNREAD_INPUT.to_string(),
                crate::remedy::SOURCE_FILE_EDIT
                    .remedy()
                    .and(&crate::remedy::OUTWARD_ACTION.remedy()),
            ));
            continue;
        }
        if levels.headless_peer_runs.is_active() {
            if let Some(run) = super::headless::raw_run(&code) {
                violations.push(crate::hooks::exec_guard::headless_violation(
                    levels.headless_peer_runs,
                    &run,
                ));
            }
        }
        for word in outward::literal_words(&code) {
            if levels.secret_reads.is_active() && !fields.contains(&word) {
                // An error is a check that could not finish: it refuses and
                // names its cause, never reads as "not a secret".
                let message = match secret_path_result(&word, cwd, home, None) {
                    Ok(false) => None,
                    Ok(true) => Some(format!("interpreter code names the secret store `{word}`")),
                    Err(why) => Some(format!("cannot verify an interpreter code literal: {why}")),
                };
                if let Some(message) = message {
                    violations.push(Violation::new(
                        "security.secret_reads",
                        levels.secret_reads,
                        message,
                        crate::remedy::OUTWARD_ACTION.remedy(),
                    ));
                }
            }
            // Only path-like literals need filesystem metadata. Ordinary code
            // identifiers cannot be enforcement paths.
            let authority = (word.contains('/') || word.starts_with('.'))
                && crate::hooks::edit_guard::repository_authority_target(
                    &cwd.join(&word),
                    root,
                    false,
                );
            if authority {
                violations.push(Violation::always_blocking(
                    "git.hook_integrity",
                    format!("interpreter code names policy authority metadata `{word}`"),
                    &super::arguments::authority_route(),
                ));
                continue;
            }
            if integrity.is_active() && (word.contains('/') || word.starts_with('.')) {
                match crate::hooks::edit_guard::enforcement_path(&word, cwd, root, home) {
                    Ok(false) => {}
                    result => violations.push(Violation::new(
                        "git.hook_integrity",
                        integrity,
                        match result {
                            Ok(true) => {
                                format!("interpreter code names the enforcement path `{word}`")
                            }
                            Err(why) => format!("cannot inspect interpreter path `{word}`: {why}"),
                            Ok(false) => unreachable!(),
                        },
                        crate::remedy::HOOK_INTEGRITY.remedy(),
                    )),
                }
            }
        }
    }
    if levels.secret_reads.is_active() {
        violations.extend(code_reads_where_calls_run(
            command, cwd, home, levels, &languages,
        ));
    }
    violations
}

/// Every interpreter code body on the line, each with the language whose
/// program text it is alone (see [`outward::interpreter_bodies_with_language`]),
/// or `None` where any reading of it is something else.
fn code_languages(
    command: &str,
    visible: &str,
    cwd: &Path,
    home: Option<&Path>,
) -> std::collections::HashMap<String, Option<&'static str>> {
    let mut languages: std::collections::HashMap<String, Option<&'static str>> =
        std::collections::HashMap::new();
    for (code, language) in outward::interpreter_bodies_with_language(visible) {
        languages
            .entry(code)
            .and_modify(|known| {
                if *known != language {
                    *known = None;
                }
            })
            .or_insert(language);
    }
    // A call carries a heredoc body without its closing line: it is the
    // start of that body, read from the same first character, so it takes
    // the body's language when every body it begins has the same one.
    let bodies: Vec<(String, Option<&'static str>)> = languages
        .iter()
        .map(|(code, language)| (code.clone(), *language))
        .collect();
    for call in outward::interpreter_calls_with_home(command, cwd, home) {
        for code in call.code {
            let mut begun = bodies
                .iter()
                .filter(|(body, _)| !code.is_empty() && body.starts_with(code.as_str()))
                .map(|(_, language)| *language);
            let language = match begun.next() {
                Some(first) if begun.all(|other| other == first) => first,
                _ => None,
            };
            languages
                .entry(code)
                .and_modify(|known| {
                    if *known != language {
                        *known = None;
                    }
                })
                .or_insert(language);
        }
    }
    languages
}

/// The dotted names `code`, program text of `language` (`python`, `node`
/// or `ruby`), uses as field accesses (`theme.key`): an identifier and one
/// or more `.identifier`, outside every string literal and comment, not
/// beside a quote, and not the first argument of a call whose name opens,
/// reads, loads or runs something (`open(server.key)`). Such a name is an
/// expression, never a file name, so the secret-name check skips it. A name
/// in a string, a path with a slash or a leading dot, and any word the
/// reader cannot place outside a string keep the check (false match of 28
/// December 2026).
///
/// The exception is judged by position: a name is returned only when every
/// place it stands in `code` (each word [`outward::literal_words`] gives)
/// is such a field access. A real field access never takes the finding
/// away from the same name quoted, in a comment or in an open call
/// elsewhere in the program (repair round of 28 December 2026).
fn field_accesses(code: &str, language: &str) -> std::collections::HashSet<String> {
    let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for word in outward::literal_words(code) {
        *counts.entry(word).or_default() += 1;
    }
    field_access_counts(code, language)
        .into_iter()
        .filter(|(word, seen)| counts.get(word) == Some(seen))
        .map(|(word, _)| word)
        .collect()
}

/// How many times each dotted name stands as a field access in `code`
/// ([`field_accesses`]).
fn field_access_counts(code: &str, language: &str) -> std::collections::HashMap<String, usize> {
    let chars: Vec<char> = code.chars().collect();
    let mut fields: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut at = 0;
    // The character that ends the string being read, and whether it is a
    // Python triple-quoted delimiter (`"""` or `'''`).
    let mut closing: Option<(char, bool)> = None;
    while at < chars.len() {
        let c = chars[at];
        if let Some((close, triple)) = closing {
            if c == '\\' {
                at += 2;
                continue;
            }
            if triple {
                if c == close
                    && chars.get(at + 1) == Some(&close)
                    && chars.get(at + 2) == Some(&close)
                {
                    closing = None;
                    at += 3;
                    continue;
                }
            } else if c == close {
                closing = None;
            }
            at += 1;
            continue;
        }
        let next = chars.get(at + 1).copied();
        let line_comment = match language {
            "node" => c == '/' && next == Some('/'),
            _ => c == '#',
        };
        if line_comment {
            while at < chars.len() && chars[at] != '\n' {
                at += 1;
            }
            continue;
        }
        if language == "node" && c == '/' && next == Some('*') {
            at += 2;
            while at < chars.len() && !(chars[at] == '*' && chars.get(at + 1) == Some(&'/')) {
                at += 1;
            }
            at += 2;
            continue;
        }
        if matches!(c, '\'' | '"' | '`') {
            if language == "python"
                && matches!(c, '\'' | '"')
                && chars.get(at + 1) == Some(&c)
                && chars.get(at + 2) == Some(&c)
            {
                closing = Some((c, true));
                at += 3;
            } else {
                closing = Some((c, false));
                at += 1;
            }
            continue;
        }
        // Ruby's percent literals: `%q(...)`, `%w[...]`, `%(...)`.
        if language == "ruby" && c == '%' {
            if let Some((close, next_at)) = ruby_percent_literal(&chars, at) {
                closing = Some((close, false));
                at = next_at;
                continue;
            }
        }
        if !outward::path_char(c) {
            at += 1;
            continue;
        }
        // A whole word as `outward::literal_words` splits it.
        let start = at;
        while at < chars.len() && outward::path_char(chars[at]) {
            at += 1;
        }
        let word: String = chars[start..at].iter().collect();
        let beside_quote = |c: Option<&char>| c.is_some_and(|c| matches!(c, '\'' | '"' | '`'));
        if dotted_name(&word)
            && !beside_quote(start.checked_sub(1).and_then(|before| chars.get(before)))
            && !beside_quote(chars.get(at))
            && !opening_call_argument(&chars[..start])
        {
            *fields.entry(word).or_default() += 1;
        }
    }
    fields
}

/// Ruby percent literal opener at `at` (`%q(...)`, `%w[...]`, `%(...)`):
/// returns `(closing_delimiter, index_after_opener)`.
fn ruby_percent_literal(chars: &[char], at: usize) -> Option<(char, usize)> {
    let mut open = at + 1;
    if chars
        .get(open)
        .is_some_and(|kind| "qQwWiIrsx".contains(*kind))
    {
        open += 1;
    }
    let close = match chars.get(open).copied() {
        Some('(') => ')',
        Some('[') => ']',
        Some('{') => '}',
        Some('<') => '>',
        Some(delim @ ('|' | '!' | '/')) => delim,
        _ => return None,
    };
    Some((close, open + 1))
}

/// Whether `word` is an identifier followed by one or more `.identifier`.
fn dotted_name(word: &str) -> bool {
    let identifier = |part: &str| {
        part.chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == '$')
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
    };
    let mut parts = word.split('.');
    parts.next().is_some_and(identifier) && {
        let rest: Vec<&str> = parts.collect();
        !rest.is_empty() && rest.into_iter().all(identifier)
    }
}

/// Whether the text `before` a word ends in the opening parenthesis of a
/// call whose name opens, reads, loads or runs something, so the word is
/// that call's first argument.
fn opening_call_argument(before: &[char]) -> bool {
    let mut end = before.len();
    while end > 0 && before[end - 1].is_whitespace() {
        end -= 1;
    }
    if end == 0 || before[end - 1] != '(' {
        return false;
    }
    let mut start = end - 1;
    while start > 0
        && (before[start - 1].is_alphanumeric() || matches!(before[start - 1], '_' | '$' | '.'))
    {
        start -= 1;
    }
    let callee: String = before[start..end - 1].iter().collect();
    let name = callee.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    [
        "open", "read", "load", "file", "path", "exec", "spawn", "system", "run", "require",
        "import", "source", "eval",
    ]
    .iter()
    .any(|verb| name.contains(verb))
}

/// Code runs in the directory its call runs in: one a launcher moves to
/// (`env -C`) or the interpreter's own (`ruby -C`, `pwsh
/// -WorkingDirectory`). Its literals are judged there as well as in the
/// line's directory. In a directory the guard cannot establish, a relative
/// literal that could name a secret refuses (TSK-1002 review 03).
fn code_reads_where_calls_run(
    command: &str,
    cwd: &Path,
    home: Option<&Path>,
    levels: &SecuritySection,
    languages: &std::collections::HashMap<String, Option<&'static str>>,
) -> Vec<Violation> {
    let mut violations = Vec::new();
    for call in outward::interpreter_calls_with_home(command, cwd, home) {
        // Inline code after a directory change the guard cannot establish
        // refuses: the guard does not read names out of code it cannot
        // place (TSK-1002 review 03, ruling 4). Arguments without inline
        // code keep the operand rules.
        if call.cwd.is_none() {
            if !call.code.is_empty() {
                violations.push(Violation::new(
                    "security.secret_reads",
                    levels.secret_reads,
                    "cannot verify interpreter code: it runs after a directory change the guard cannot establish".into(),
                    crate::remedy::SECRET_SELECTION.remedy(),
                ));
            }
            continue;
        }
        let dir = call.cwd.clone().and_then(|start| {
            call.chdir.iter().try_fold(start, |dir, change| {
                match outward::directory_operand(change, home) {
                    outward::DirChange::To(target) => outward::physical_join(&dir, &target),
                    outward::DirChange::Unknown => None,
                }
            })
        });
        if dir.as_deref() == Some(cwd) {
            continue;
        }
        let Some(dir) = dir else {
            // The interpreter's own directory option cannot be established:
            // its inline code refuses whole, as after any other unknown
            // directory change (ruling 4).
            if !call.code.is_empty() {
                violations.push(Violation::new(
                    "security.secret_reads",
                    levels.secret_reads,
                    "cannot verify interpreter code: cannot establish the directory the code runs in".into(),
                    crate::remedy::OUTWARD_ACTION.remedy(),
                ));
            }
            continue;
        };
        for code in &call.code {
            let fields = languages
                .get(code)
                .copied()
                .flatten()
                .map(|language| field_accesses(code, language))
                .unwrap_or_default();
            for word in outward::literal_words(code) {
                if fields.contains(&word) {
                    continue;
                }
                let message = match secret_path_result(&word, &dir, home, None) {
                    Ok(false) => continue,
                    Ok(true) => format!(
                        "interpreter code names the secret store `{word}` in the directory it runs in"
                    ),
                    Err(why) => format!(
                        "cannot verify an interpreter code literal in the directory it runs in: {why}"
                    ),
                };
                violations.push(Violation::new(
                    "security.secret_reads",
                    levels.secret_reads,
                    message,
                    crate::remedy::OUTWARD_ACTION.remedy(),
                ));
            }
        }
    }
    violations
}

/// Whether a relative word, read in a directory the guard cannot establish,
/// could name a secret: joined to any directory on the way to a protected
/// home path, or to a directory outside the home, it names a protected
/// path. An absolute or home word is judged as written; a parent component
/// can reach any directory, so it could.
fn relative_may_name_secret(word: &str) -> Result<bool, &'static str> {
    let slashed = word.replace('\\', "/");
    let drive = slashed
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphabetic)
        && slashed.as_bytes().get(1) == Some(&b':');
    if slashed.starts_with(['/', '~']) || drive {
        return Ok(false);
    }
    let word = slashed.trim_start_matches("./");
    if word.is_empty() {
        return Ok(false);
    }
    if word.split('/').any(|part| part == "..") {
        return Ok(true);
    }
    for dir in protected_dirs() {
        if secret_path_spelling_checked(&format!("{dir}/{word}"), None, Some(true))? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether a relative word names a secret in some directory: its name is a
/// secret basename, or its path is a secret below a protected home
/// directory (`auth.json`, `.codex/auth.json`, `id_rsa`), by the same
/// names the absolute-path checks use. After a parent component
/// the rest may start anywhere, so only the rest is judged. This is the
/// rule for a relative operand read after a directory change the guard
/// cannot establish (TSK-1002 review 02).
fn relative_names_secret(word: &str) -> Result<bool, &'static str> {
    let word = word.replace('\\', "/");
    let drive = word.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && word.as_bytes().get(1) == Some(&b':');
    if word.starts_with(['/', '~']) || drive {
        return Ok(false);
    }
    let word = word
        .rsplit_once("/../")
        .map_or(word.as_str(), |(_, rest)| rest)
        .trim_start_matches("../")
        .trim_start_matches("./");
    if word.is_empty() || word == ".." || word == "." {
        return Ok(false);
    }
    // A name counts where its own spelling makes the path secret: in a
    // directory denied as a whole every name is secret, which says nothing
    // about this name, so an ordinary name of the same depth is the control.
    let ordinary = word
        .split('/')
        .map(|_| "__codeflow_ordinary_name__")
        .collect::<Vec<_>>()
        .join("/");
    for dir in protected_dirs() {
        // Negated control: a spelling the matcher cannot judge inside its
        // bound is an error carrying the cause, so the negation cannot turn
        // it into an allow.
        let named = secret_path_spelling_checked(&format!("{dir}/{word}"), None, Some(true))?;
        let control = secret_path_spelling_checked(&format!("{dir}/{ordinary}"), None, Some(true))?;
        if named && !control {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The home directories on the way to a protected path, with the home and
/// a directory outside it, where a relative word may be read.
fn protected_dirs() -> &'static [String] {
    static DIRS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    DIRS.get_or_init(|| {
        let table = actions::table();
        let rules = table
            .claude_read_groups
            .iter()
            .filter(|group| group.carveouts.is_empty())
            .flat_map(|group| group.denies.iter())
            .filter_map(|rule| rule.strip_prefix("Read(")?.strip_suffix(')'))
            .chain(table.sandbox_read_denies.iter().map(String::as_str));
        let mut dirs = vec!["~".to_string(), "/__unknown_directory__".to_string()];
        for rule in rules.filter(|rule| rule.starts_with("~/")) {
            let mut dir = "~".to_string();
            for part in rule[2..].split('/') {
                if crate::hooks::git_guard::has_glob(part) {
                    break;
                }
                dir = format!("{dir}/{part}");
                dirs.push(dir.clone());
            }
        }
        dirs.sort();
        dirs.dedup();
        dirs
    })
}

/// Whether `call` invokes `grep` (including `egrep`, `fgrep`, `rg`) or
/// `git grep`, so `security.secret_reads` selection and verification refusals
/// name the Grep tool and single-quoted literal paths (TSK-1752).
fn is_grep_call(call: &outward::Unwrapped) -> bool {
    let Some((program, rest)) = call.args.split_first() else {
        return false;
    };
    let name = super::unresolved::writer_name(program);
    if matches!(name, "grep" | "egrep" | "fgrep" | "rg") {
        return true;
    }
    crate::hooks::git_guard::git_arguments(program, rest).is_some_and(|git| {
        crate::hooks::git_guard::git_subcommand(&git).is_some_and(|(sub, _)| sub == "grep")
    })
}

/// The remedy for a `security.secret_reads` selection or verification refusal:
/// [`GREP_SEARCH`] for `grep` / `git grep` calls, [`SECRET_SELECTION`]
/// otherwise.
fn secret_selection_remedy(grep_call: bool) -> crate::remedy::Remedy {
    if grep_call {
        crate::remedy::GREP_SEARCH.remedy()
    } else {
        crate::remedy::SECRET_SELECTION.remedy()
    }
}

/// Whether `name` is a shell or an interpreter, which runs a file it is
/// given: a refusal of an operand it cannot read also names the edit tool.
fn runs_program_files(name: &str) -> bool {
    outward::interpreter_family(name).is_some() || crate::hooks::git_guard::is_shell(name)
}

/// Name the Write or Edit tool first in each refusal of a line that only
/// writes text to an ordinary file (TSK-1621). Only the words of a refusal
/// change: no finding is added, dropped or moved to another level.
///
/// The line must be one [`text_write`] reads, so it runs nothing. Its file
/// must be new or plain, no enforcement file and no secret file. `judge`
/// must find nothing in the same line without its text, so every finding is
/// about the text and none about the file. Where one of these is not shown,
/// the refusal keeps its own words. Only the whole command of a hook call is
/// given here ([`evaluate_call`]), never a command it carries.
///
/// [`evaluate_call`]: crate::hooks::exec_guard::evaluate_call
/// [`text_write`]: super::prose::text_write
pub(crate) fn name_text_file_write(
    command: &str,
    cwd: &Path,
    root: &Path,
    findings: &mut [Violation],
    judge: impl FnOnce(&str) -> Vec<Violation>,
) {
    if !crate::hooks::any_blocking(findings) {
        return;
    }
    let Some(write) = super::prose::text_write(command) else {
        return;
    };
    let home = crate::portable_path::user_home();
    let home = home.as_deref();
    let ordinary = super::prose::writes_are_plain_files(std::slice::from_ref(&write.target), cwd)
        && crate::hooks::edit_guard::enforcement_path(&write.target, cwd, root, home) == Ok(false)
        && secret_path_result(&write.target, cwd, home, None) == Ok(false);
    if !ordinary || !judge(&write.without_text).is_empty() {
        return;
    }
    for finding in findings {
        if finding.level == PolicyLevel::Block {
            finding.remedy = crate::remedy::TEXT_FILE_WRITE.remedy().and(&finding.remedy);
        }
    }
}

/// The refusal a Git input verdict makes, if any.
fn git_input_violation(
    levels: &SecuritySection,
    result: Result<bool, &'static str>,
    grep_call: bool,
) -> Option<Violation> {
    let reason = match result {
        Ok(false) => return None,
        Ok(true) => "Git input names a secret file or object path".to_string(),
        Err(why) => format!("cannot verify Git input: {why}"),
    };
    Some(Violation::new(
        "security.secret_reads",
        levels.secret_reads,
        reason,
        secret_selection_remedy(grep_call),
    ))
}

/// `call` with a Git alias expanded, so it is judged by its expansion
/// (TSK-1002 review 07). Spellings the guard refuses in any Git call,
/// pathspec magic and share or namespace words among them, refuse before
/// the lookup touches anything (reviews 08 and 09).
fn expanded_alias(
    call: outward::Unwrapped,
    command: &str,
) -> Result<outward::Unwrapped, &'static str> {
    let share =
        |dir: &Path| unmapped_share_root(Path::new("/"), &crate::portable_path::slashed(dir));
    git_reads::refused_form(&call)?;
    let expanded = git_reads::expand_alias(&call, command, &share)?.unwrap_or(call);
    // An alias value can hold any spelling a command line can.
    git_reads::refused_form(&expanded)?;
    Ok(expanded)
}

/// `call` with a Git alias expanded, for a check outside this module.
///
/// # Errors
///
/// Why the alias or its expansion cannot be read.
pub(crate) fn git_alias_expanded(
    call: outward::Unwrapped,
    command: &str,
) -> Result<outward::Unwrapped, &'static str> {
    expanded_alias(call, command)
}

/// A `GIT_*` variable the guard has not classified may move what Git reads
/// (TSK-1002 Codex review 10): unlisted means unknown.
fn git_environment_violation(command: &str, levels: &SecuritySection) -> Option<Violation> {
    let why = crate::security::git_preflight::unclassified_environment(command)
        .map(|name| format!("cannot establish what Git reads under `{name}`"))
        .or_else(|| {
            crate::security::git_preflight::exec_path_option(command).then(|| {
                "cannot establish the helper programs Git runs from `--exec-path`".to_string()
            })
        })?;
    Some(Violation::new(
        "security.secret_reads",
        levels.secret_reads,
        format!("cannot verify Git input: {why}"),
        crate::remedy::SECRET_SELECTION.remedy(),
    ))
}

fn secret_reads(
    command: &str,
    levels: &SecuritySection,
    cwd: &Path,
    home: Option<&Path>,
) -> Vec<Violation> {
    secret_reads_at(command, levels, cwd, home, 0)
}

/// Why a call's program word cannot be judged, if it cannot: one the shell
/// fills in at run time that the guard does not resolve (`$P`, `"$P"`,
/// `${P}`, after any launcher), refused as cannot-verify. A variable whose
/// value holds blanks (`P='cat x'; $P`) stays unresolved, since the shell
/// splits it at run time, so it refuses the same way (TSK-1002 Fable review
/// 15). A program word that still holds blanks here, such as a quoted
/// literal path, is judged as the command line its words would split
/// into, at most twice nested. A program value Git runs is a command line
/// Git hands to a shell, judged as one
/// ([`super::git_preflight::program_runs`]). A secret store is reachable
/// from any directory, so the refusal does not depend on where the line
/// runs.
fn program_word_unverified(
    call: &outward::Unwrapped,
    cwd: &Path,
    home: Option<&Path>,
    levels: &SecuritySection,
    depth: usize,
) -> Option<String> {
    let program = call.args.first()?;
    if program == outward::FD_UNREAD_COMMAND {
        return Some(
            "cannot verify the command `fd` runs on each path it finds: name it after `-x`".into(),
        );
    }
    if crate::hooks::git_guard::unresolved_word(program) || program.contains(['\u{1}', '\u{2}']) {
        let shown: String = program
            .chars()
            .map(|ch| if ch.is_control() { '?' } else { ch })
            .collect();
        return Some(format!(
            "cannot verify the program `{shown}`: the shell fills it in at run time"
        ));
    }
    // The shell splits an unquoted expansion at its default field
    // separators: space, tab and newline.
    if !program.contains([' ', '\t', '\n']) {
        return None;
    }
    if depth >= 2 {
        return Some(format!(
            "cannot verify the program `{program}`: its words split more than the guard reads"
        ));
    }
    let quoted: Vec<String> = call.args[1..]
        .iter()
        .map(|arg| format!("'{}'", arg.replace('\'', "'\\''")))
        .collect();
    let line = std::iter::once(program.clone())
        .chain(quoted)
        .collect::<Vec<_>>()
        .join(" ");
    let dir = call.cwd.as_deref().unwrap_or(cwd);
    secret_reads_at(&line, levels, dir, home, depth + 1)
        .into_iter()
        .find(|violation| violation.level.is_active())
        .map(|violation| violation.message)
}

#[allow(clippy::too_many_lines)] // One ordered pass of the read checks over every call.
fn secret_reads_at(
    command: &str,
    levels: &SecuritySection,
    cwd: &Path,
    home: Option<&Path>,
    depth: usize,
) -> Vec<Violation> {
    let mapped_home = home
        .map(|home| crate::portable_path::guard_path(home).unwrap_or_else(|_| home.to_path_buf()));
    let home = mapped_home.as_deref();
    // Spell the working directory as the home is spelled: store and glob
    // checks compare cwd-joined text with the home's text, and a Windows cwd
    // under `RUNNER~1` would never match a mapped home (hosted run
    // 40620672525, `cat auth.{json}` in the store).
    let mapped_cwd = crate::portable_path::guard_path(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let cwd = mapped_cwd.as_path();
    let mut violations = Vec::new();
    // Every call on the line shares the line's facts, read once.
    let line = CommandLine::new(command);
    if levels.secret_reads.is_active() {
        violations.extend(git_environment_violation(command, levels));
        let calls = outward::unwrapped_commands(command, cwd, home);
        for unwrapped in calls {
            let mut grep_call = is_grep_call(&unwrapped);
            let mut unwrapped = match expanded_alias(unwrapped, command) {
                Ok(unwrapped) => unwrapped,
                Err(why) => {
                    violations.extend(git_input_violation(levels, Err(why), grep_call));
                    continue;
                }
            };
            grep_call |= is_grep_call(&unwrapped);
            // A Git call reads its relative operands from the directory its
            // `-C` options move it to (TSK-1002 Fable review 15).
            if let Some(directory) = git_repository::call_directory(&unwrapped, home) {
                unwrapped.cwd = directory;
            }
            let args = &unwrapped.args;
            if let Some(why) = program_word_unverified(&unwrapped, cwd, home, levels, depth) {
                violations.push(Violation::new(
                    "security.secret_reads",
                    levels.secret_reads,
                    why,
                    crate::remedy::SECRET_SELECTION.remedy(),
                ));
                continue;
            }
            if let Some(result) = find_given_paths(&unwrapped, home) {
                if result.as_ref().map_or(true, |secret| *secret) {
                    // `fd` is the walker that appends its paths.
                    let walker = match &unwrapped.supplier {
                        Some(outward::Supplier::Find { appends: true, .. }) => "fd",
                        _ => "find",
                    };
                    violations.push(Violation::new(
                        "security.secret_reads",
                        levels.secret_reads,
                        match result {
                            Ok(_) => format!("`{walker}` gives a command a secret file or store"),
                            Err(why) => {
                                format!("cannot verify the paths `{walker}` gives a command: {why}")
                            }
                        },
                        secret_selection_remedy(grep_call),
                    ));
                    continue;
                }
            }
            let name = args
                .first()
                .map_or("", |s| super::unresolved::writer_name(s));
            let reader_cwd = unwrapped.cwd.as_deref().unwrap_or(cwd);
            let mut recursive = recursive_read(name, &unwrapped, reader_cwd, home, &line);
            if recursive.is_some() && unwrapped.cwd.is_none() {
                recursive = Some(Err(
                    "cannot establish the recursive reader's working directory",
                ));
            }
            if let Some(result) = &recursive {
                if result.as_ref().map_or(true, |secret| *secret) {
                    violations.push(Violation::new(
                        "security.secret_reads",
                        levels.secret_reads,
                        match result {
                            Ok(_) => "a recursive reader selects a secret file or store".into(),
                            Err(why) => format!("cannot verify every recursive read path: {why}"),
                        },
                        secret_selection_remedy(grep_call),
                    ));
                    continue;
                }
            }
            let judge = |path: &str| {
                if unwrapped.cwd.is_none() && relative_names_secret(path)? {
                    return Err("cannot establish the directory the command runs in");
                }
                secret_path_result(path, reader_cwd, home, Some(false))
            };
            let pattern = |spelling: &str| secret_path_spelling_checked(spelling, home, Some(true));
            let judges = git_reads::Judges {
                path: &judge,
                pattern: &pattern,
            };
            if let Some(violation) = git_reads::reads(&unwrapped, &judges)
                .and_then(|result| git_input_violation(levels, result, grep_call))
            {
                violations.push(violation);
                continue;
            }
            if let Some(why) = git_repository::moved_repository(&unwrapped, command) {
                violations.extend(git_input_violation(levels, Err(why), grep_call));
                continue;
            }
            // A Git call that stages files it does not name is judged by
            // the files Git would stage (TSK-1002 Fable review 15).
            if let Some(result) = git_staging::staged_secret(&unwrapped, home, &judge) {
                if result.as_ref().map_or(true, |secret| *secret) {
                    violations.push(Violation::new(
                        "security.secret_reads",
                        levels.secret_reads,
                        match result {
                            Ok(_) => "the Git call stages a secret file it does not name".into(),
                            Err(why) => {
                                format!("cannot verify the files the Git call stages: {why}")
                            }
                        },
                        crate::remedy::SECRET_SELECTION.remedy(),
                    ));
                    continue;
                }
            }
            for (at, value, glob) in
                file_operands(name, args, unwrapped.expands.as_deref(), &line, reader_cwd)
            {
                if glob && recursive.is_some() {
                    continue;
                }
                let secret =
                    inspect_operand(&line, &unwrapped, (at, value, glob), reader_cwd, home);
                if secret.as_ref().map_or(true, |value| *value) {
                    let caret = secret.is_ok() && caret_pattern(&unwrapped, at, value);
                    violations.push(Violation::new(
                        "security.secret_reads",
                        levels.secret_reads,
                        match secret {
                            Err(why) => match value.strip_prefix(outward::UNVERIFIED_ENV_DIRECTORY)
                            {
                                Some(written) => format!("cannot verify `{written}`: {why}"),
                                None => format!("cannot verify file operand `{value}`: {why}"),
                            },
                            Ok(_) if caret => format!(
                                "the unquoted `{value}` is a zsh `^` negation glob that \
                                 matches a secret file or store; quote it when it is a \
                                 revision or a search pattern"
                            ),
                            Ok(_) => format!("file operand names a secret file or store `{value}`"),
                        },
                        if secret.is_err() && runs_program_files(name) {
                            crate::remedy::SOURCE_FILE_EDIT
                                .remedy()
                                .and(&crate::remedy::SECRET_SELECTION.remedy())
                        } else if secret.is_err() || (grep_call && caret) {
                            secret_selection_remedy(grep_call)
                        } else {
                            crate::remedy::OUTWARD_ACTION.remedy()
                        },
                    ));
                    break;
                }
            }
        }
    }
    violations
}

/// The verdict a Git word gets from its Git role, or `None` when its other
/// readings decide. An attached or proven text value names nothing. A Git
/// object name's path part (`HEAD:id_rsa`, `main~2:.ssh/x`, `:0:id_rsa`)
/// names a file in the tree, so it keeps the secret-name policy of a file
/// operand whatever the revision's shape and on every platform (TSK-1002
/// review 04). A revision word needs no filename mapping, but its object
/// path keeps that policy too (TSK-1002 review 03, ruling 6).
fn git_operand(
    call: &outward::Unwrapped,
    at: usize,
    value: &str,
    cwd: &Path,
    home: Option<&Path>,
) -> Option<Result<bool, &'static str>> {
    if git_text_value(call, at) {
        return Some(Ok(false));
    }
    // Git matches a pathspec pattern against the tree and history, which
    // the guard cannot list: one that could select a secret name refuses
    // (TSK-1002 review 07 sibling sweep).
    for spelling in git_reads::pathspec_pattern(call, at).unwrap_or_default() {
        match secret_path_spelling_checked(&spelling, home, Some(true)) {
            Ok(false) => {}
            Ok(true) => return Some(Err(git_reads::PATTERN)),
            Err(cause) => return Some(Err(cause)),
        }
    }
    for path in git_object_paths(call, at, value) {
        match secret_path_result(path, cwd, home, Some(false)) {
            Ok(false) => {}
            verdict => return Some(verdict),
        }
    }
    git_revision_word(call, at, value, cwd).then(|| match object_path(value) {
        Some(path) => secret_path_result(path, cwd, home, Some(false)),
        None => Ok(false),
    })
}

/// A command substitution whose output the guard cannot establish (a
/// `pwd` after a directory change inside it, any unread program) may print
/// any directory, so the path after it is judged as a relative name in an
/// unknown directory (TSK-1002 review 08), and a glob after it selects
/// entries the guard cannot list, whatever it names (review 07).
fn substitution_root_unknown(value: &str, expands: bool) -> Result<bool, &'static str> {
    let Some((_, tail)) = value.rsplit_once(['\u{1}', '\u{2}']) else {
        return Ok(false);
    };
    if expands && crate::hooks::git_guard::has_glob(tail) {
        return Ok(true);
    }
    // The separators after the substitution, slash or backslash, are
    // dropped; the name itself keeps every other character.
    let name = tail
        .char_indices()
        .find(|(_, ch)| !matches!(ch, '/' | '\\'))
        .map_or("", |(at, _)| &tail[at..]);
    relative_names_secret(name)
}

/// Whether a word holding a command substitution the guard did not resolve
/// into it may name a secret: each such part stands for any text, slashes
/// included, so the word is judged as the pattern it can match, in the
/// directory it is read in (TSK-1002 Fable review 14:
/// `cat ~/.codex/$(echo auth).json`). A word is judged whole, never by its
/// tail alone.
fn substitution_may_name_secret(
    value: &str,
    cwd: &Path,
    home: Option<&Path>,
) -> Result<bool, &'static str> {
    // A word that starts with the substitution has no spelled directory:
    // [`substitution_root_unknown`] judges what follows it.
    let Some(first) = value.find(['\u{1}', '\u{2}']).filter(|at| *at > 0) else {
        return Ok(false);
    };
    let whole = value.replace(['\u{1}', '\u{2}'], "*");
    let below = format!("{}*/**", &value[..first]);
    for pattern in [whole, below] {
        let rooted = pattern.starts_with('~') || Path::new(&pattern).is_absolute();
        let pattern = if rooted {
            pattern
        } else {
            format!(
                "{}/{pattern}",
                crate::portable_path::slashed(cwd).trim_end_matches('/')
            )
        };
        if secret_path_spelling_checked(&pattern, home, Some(true))? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// File operands retain their command-position provenance. Declared links
/// add possible real paths before they exist on disk; virtual script
/// descriptors keep the interpreter's existing best-effort code boundary.
#[allow(clippy::too_many_lines)] // Ordered per-operand secret-read checks.
fn inspect_operand(
    line: &CommandLine<'_>,
    call: &outward::Unwrapped,
    operand: (usize, &str, bool),
    cwd: &Path,
    home: Option<&Path>,
) -> Result<bool, &'static str> {
    let (at, value, glob) = operand;
    if value.starts_with(outward::UNVERIFIED_ENV_DIRECTORY) {
        return Err("cannot establish the directory env runs the command in");
    }
    // After a directory change the guard cannot establish, of any kind, a
    // relative operand that could name a secret refuses (TSK-1002 review
    // 02); other relative operands keep their verdicts below.
    if call.cwd.is_none() && relative_names_secret(value)? {
        return Err("cannot establish the directory the command runs in");
    }
    if value == "__unverified_transfer_input" {
        return Err("cannot establish a transfer option's quoted input filename");
    }
    if let Some(verdict) = git_operand(call, at, value, cwd, home) {
        return verdict;
    }
    let name = call
        .args
        .first()
        .map_or("", |program| super::unresolved::writer_name(program));
    if matches!(name, "rsync" | "scp")
        && remote_endpoint(value)
        && super::unresolved::writer_effects(name, &call.args[1..], &[])
            .and_then(|effects| effects.copy)
            .and_then(|copy| copy.dest)
            .as_deref()
            == Some(value)
    {
        // A parsed remote destination is not a local content-read operand.
        return Ok(false);
    }
    if outward::descriptor_program(value)
        && (crate::hooks::git_guard::is_shell(name) || outward::interpreter_family(name).is_some())
    {
        return Ok(false);
    }
    let supplied = matches!(call.supplier, Some(outward::Supplier::Find { .. }))
        && matches!(value, "$1" | "${1}" | "$@" | "${@}" | "$*" | "${*}");
    let certified_go_env = super::readonly_probes::is_certified_go_env_probe(line.text());
    if certified_go_env && name == "go" && call.args.get(1).is_some_and(|sub| sub == "env") {
        return Ok(false);
    }
    let certified_go_env_metadata =
        certified_go_env && super::readonly_probes::is_metadata_only_probe_program(name);
    if !supplied
        && !certified_go_env_metadata
        && call.unresolved.iter().any(|word| {
            crate::hooks::git_guard::command_argv(word)
                .iter()
                .any(|part| part.contains(value))
        })
    {
        return Err("the file operand is supplied at run time and its paths cannot be established");
    }
    let expands = glob
        || call
            .expands
            .as_ref()
            .is_none_or(|flags| flags.get(at).copied().unwrap_or(true));
    if substitution_root_unknown(value, expands)? {
        return Err("cannot establish the directory a command substitution prints");
    }
    if substitution_may_name_secret(value, cwd, home)? {
        return Err("cannot establish the text a command substitution prints in this path");
    }
    if expands
        && crate::hooks::git_guard::has_glob(value)
        && crate::hooks::git_guard::dot_glob_option(line.text()).is_some()
    {
        return Err("shell options change which hidden paths the glob selects");
    }
    // A relative glob or search selector in a directory the guard cannot
    // establish selects entries it cannot list, so no name check clears it
    // (TSK-1002 review 06). A rooted glob does not depend on it.
    if call.cwd.is_none()
        && (glob
            || expands
                && crate::hooks::git_guard::has_glob(value)
                && !value.starts_with("~/")
                && !Path::new(value).is_absolute())
    {
        return Err("cannot establish the glob's working directory");
    }
    if glob {
        return secret_search_glob(
            value,
            name,
            &call.args,
            call.expands.as_deref(),
            cwd,
            home,
            line,
            &call.links,
        );
    }
    let symbolic_link = name == "ln"
        && call.args.iter().skip(1).any(|arg| {
            arg == "--symbolic"
                || arg == "--symbolic-link"
                || arg.starts_with('-') && !arg.starts_with("--") && arg.contains('s')
        });
    let reading = (!symbolic_link).then_some(expands);
    if secret_path_result(value, cwd, home, reading)? {
        return Ok(true);
    }
    for mapped in super::composed::paths::linked_paths(value, cwd, &call.links)
        .map_err(|_| "cannot resolve a read through a link declared on this line")?
    {
        if secret_path_result(&secret_path_text(&mapped)?, cwd, home, reading)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The object path of a `REV:PATH` Git word: the text after its first `:`
/// outside a `@{...}` selector (`HEAD@{1}:a`), when not empty. `None` for a
/// word with no object path.
fn object_path(word: &str) -> Option<&str> {
    let mut depth = 0usize;
    for (at, ch) in word.char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            ':' if depth == 0 => {
                return Some(&word[at + 1..]).filter(|path| !path.is_empty());
            }
            _ => {}
        }
    }
    None
}

/// Long options whose attached value (`--format=...`) is text in every Git
/// command that takes one: a format, a search pattern, a person or a date.
const GIT_TEXT_OPTIONS: &[&str] = &[
    "--format=",
    "--pretty=",
    "--grep=",
    "--author=",
    "--committer=",
    "--since=",
    "--until=",
    "--after=",
    "--before=",
    "--date=",
];

/// Options of `log`, `show` and `whatchanged` whose separate value is text
/// (a pickaxe string, a search pattern, a person, a date or a count).
const GIT_LOG_TEXT_VALUED: &[&str] = &[
    "-S",
    "-G",
    "--grep",
    "--author",
    "--committer",
    "--since",
    "--until",
    "--after",
    "--before",
    "-n",
    "--max-count",
    "--skip",
];

/// Options of `log`, `show` and `whatchanged` known to take no separate
/// value. Any other option word leaves the roles after it unknown.
const GIT_LOG_FLAGS: &[&str] = &[
    "-p",
    "-u",
    "-s",
    "-m",
    "-i",
    "-E",
    "-F",
    "-P",
    "--patch",
    "--no-patch",
    "--stat",
    "--shortstat",
    "--numstat",
    "--name-only",
    "--name-status",
    "--oneline",
    "--all",
    "--graph",
    "--decorate",
    "--no-decorate",
    "--merges",
    "--no-merges",
    "--first-parent",
    "--reverse",
    "--follow",
    "--pickaxe-regex",
    "--pickaxe-all",
    "--regexp-ignore-case",
    "--extended-regexp",
    "--fixed-strings",
    "--perl-regexp",
    "--all-match",
    "--invert-grep",
    "--abbrev-commit",
    "--no-abbrev-commit",
    "--date-order",
    "--topo-order",
    "--color",
    "--no-color",
    "--no-pager",
    "--full-history",
    "--source",
];

/// Whether the word at `at` is text by a Git object subcommand's option
/// grammar: the attached value of a text option (`--format=a:b`), or for
/// `log`, `show` and `whatchanged` the value of a pickaxe, search, person,
/// date or count option, attached (`-Ga:b`) or separate (`-G a:b`). A role
/// is proven only when every option word before it is one the grammar
/// knows: a separate value can itself look like an option (`-S -m
/// HEAD:x`), and an unknown option may consume the next word, so after an
/// unknown option every word is judged (TSK-1002 review 06).
fn git_text_value(call: &outward::Unwrapped, at: usize) -> bool {
    let Some((program, rest)) = call.args.split_first() else {
        return false;
    };
    let Some(git) = crate::hooks::git_guard::git_arguments(program, rest) else {
        return false;
    };
    let Some((subcommand, tail)) = crate::hooks::git_guard::git_subcommand(&git) else {
        return false;
    };
    let start = call.args.len() - tail.len();
    if !git_reads::object_reader(subcommand) || at < start || at >= call.args.len() {
        return false;
    }
    let log = matches!(subcommand, "log" | "show" | "whatchanged");
    let attached = |word: &str| {
        GIT_TEXT_OPTIONS
            .iter()
            .any(|option| word.starts_with(option))
            || log && (word.starts_with("-S") || word.starts_with("-G")) && word.len() > 2
    };
    let mut index = start;
    while index < at {
        let word = call.args[index].as_str();
        index += 1;
        if word == "--" {
            return false;
        }
        if !word.starts_with('-') || word == "-" {
            continue;
        }
        let count = word.len() > 1 && word[1..].bytes().all(|byte| byte.is_ascii_digit());
        if attached(word)
            || count
            || log && GIT_LOG_FLAGS.contains(&word)
            || word.starts_with("--") && word.contains('=')
        {
            continue;
        }
        if log && GIT_LOG_TEXT_VALUED.contains(&word) {
            if index == at {
                return true;
            }
            index += 1;
            continue;
        }
        return false;
    }
    attached(&call.args[at])
}

/// Every path a Git object operand may name. For a subcommand that takes
/// objects, any operand before `--`, a separate option value included, or
/// the attached value of an option not listed as text, may be `REV:PATH`
/// with any revision spelling Git accepts
/// (`HEAD:x`, `ref!name:x`, `HEAD^{/a:b}:x`, `:0:x`, `$(...):x`). The guard
/// does not parse revision syntax; it reads the text after every `:` as a
/// possible object path, so a secret name there refuses whatever comes
/// before it (TSK-1002 Codex review 05, fail closed).
fn git_object_paths<'a>(call: &outward::Unwrapped, at: usize, value: &'a str) -> Vec<&'a str> {
    let Some((program, rest)) = call.args.split_first() else {
        return Vec::new();
    };
    let Some(git) = crate::hooks::git_guard::git_arguments(program, rest) else {
        return Vec::new();
    };
    let Some((subcommand, tail)) = crate::hooks::git_guard::git_subcommand(&git) else {
        return Vec::new();
    };
    // Every command's operands may name an object except the commands
    // proven to take text: a commit message or a remote spelling is not an
    // object (TSK-1002 reviews 07 and Codex 07).
    let start = call.args.len() - tail.len();
    if !git_reads::object_reader(subcommand)
        || at < start
        || value.starts_with('-')
        || call.args[start..at].iter().any(|word| word == "--")
        || git_text_value(call, at)
    {
        return Vec::new();
    }
    value
        .match_indices(':')
        .map(|(colon, _)| &value[colon + 1..])
        .filter(|path| !path.is_empty())
        .collect()
}

/// A Git operand in revision form that names a short-name component but no
/// path is a revision, not a file operand, so it needs no Windows
/// short-name mapping (`git rebase -x 'cargo test' HEAD~3`). Git reads a
/// word before `--` as a revision unless a path by that name exists: a
/// non-revision operand must name an existing path, and a word that is both
/// is refused as ambiguous. The word stays a file operand when a path by
/// that name exists in the directory Git runs in or its work tree, after
/// `--`, with `--no-index`, with a `-C` or work tree the guard cannot read,
/// beside a link made earlier on the line, or when its path cannot be
/// classified. A `REV:PATH` object name (`HEAD~1:README.md`) is judged by
/// its revision part, the name a Windows stream suffix would leave.
fn git_revision_word(call: &outward::Unwrapped, at: usize, value: &str, cwd: &Path) -> bool {
    let Some((program, rest)) = call.args.split_first() else {
        return false;
    };
    // On Windows `HEAD~1:README.md` opens a stream of the file `HEAD~1`, so
    // that file is what must not exist (hosted run 40693120060).
    let probe = if cfg!(windows) {
        stream_base(value)
    } else {
        value.to_string()
    };
    if !call.links.is_empty()
        || !(crate::portable_path::has_short_component(value)
            || crate::portable_path::has_short_component(&stream_base(value)))
        || !crate::hooks::git_guard::revision_word(value)
    {
        return false;
    }
    let Some(git) = crate::hooks::git_guard::git_arguments(program, rest) else {
        return false;
    };
    let Some((_, tail)) = crate::hooks::git_guard::git_subcommand(&git) else {
        return false;
    };
    let start = call.args.len() - tail.len();
    if at < start
        || call.args[start..at].iter().any(|word| word == "--")
        || tail.iter().any(|word| word == "--no-index")
    {
        return false;
    }
    // Git checks the word against the directory it runs in, which `cwd`
    // already holds with the call's `-C` options, and, with a work tree
    // option, against that tree's top. The word must name nothing in
    // either; `--git-dir` alone moves neither.
    let directory = cwd.to_path_buf();
    let mut trees = Vec::new();
    let globals = &git[..git.len() - tail.len() - 1];
    let mut words = globals.iter();
    while let Some(word) = words.next() {
        let (tree, location) = match word.as_str() {
            // Joined into `cwd` already; one the guard cannot read leaves
            // the word a possible file.
            "-C" => (false, words.next().map(String::as_str)),
            "--work-tree" => (true, words.next().map(String::as_str)),
            "-c" => match words.next().and_then(|setting| setting.split_once('=')) {
                Some((key, value)) if key.eq_ignore_ascii_case("core.worktree") => {
                    (true, Some(value))
                }
                _ => continue,
            },
            _ => match word.strip_prefix("--work-tree=") {
                Some(value) => (true, Some(value)),
                None => continue,
            },
        };
        let Some(location) = location else {
            continue;
        };
        if crate::hooks::git_guard::expands(location)
            || location.starts_with('~')
            || crate::hooks::git_guard::has_glob(location)
        {
            return false;
        }
        if tree {
            trees.push(outward::lexical_join(&directory, Path::new(location)));
        }
    }
    std::iter::once(directory).chain(trees).all(|base| {
        matches!(
            crate::absence::entry(&outward::lexical_join(&base, Path::new(&probe))),
            Ok(crate::absence::Entry::Creatable | crate::absence::Entry::Impossible)
        )
    })
}

/// `reader` is `Some` for a reader's argument, saying whether the shell
/// expands it as a pattern, and `None` for a literal in interpreter code.
/// `Err` is a check that could not finish, with its cause.
fn secret_path_result(
    word: &str,
    cwd: &Path,
    home: Option<&Path>,
    reader: Option<bool>,
) -> Result<bool, &'static str> {
    // A directory change on the line can name a short-name directory; spell
    // it as the home is spelled before any store or glob comparison.
    let mapped_cwd = crate::portable_path::guard_path(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let cwd = mapped_cwd.as_path();
    // Read a namespace spelling as the path Windows opens before any name
    // is trimmed: a verbatim name keeps a trailing dot or space, so one the
    // ordinary path would change refuses (review 01, B6).
    let namespace = if cfg!(windows) {
        match crate::portable_path::namespace_spelling(&word.replace('\\', "/")) {
            Ok(mapped) => mapped,
            Err(_) if reader.is_none() && stream_base(word) != word => {
                return secret_path_result(&stream_base(word), cwd, home, reader);
            }
            Err(_) => return Err("cannot establish a Windows path's mapped filename"),
        }
    } else {
        None
    };
    let word = namespace.as_deref().unwrap_or(word);
    let spelling = crate::portable_path::filesystem_spelling(word);
    let word = spelling.as_str();
    let expanded_word = word
        .strip_prefix("$HOME/")
        .or_else(|| word.strip_prefix("${HOME}/"))
        .map(|suffix| format!("~/{suffix}"));
    let word = expanded_word.as_deref().unwrap_or(word);
    // A named home may be another user's, but the configured store suffix
    // remains sensitive. Never let a leading slash replace the joined home.
    let tilde_word = (reader != Some(false))
        .then(|| {
            word.strip_prefix('~')
                .and_then(|tail| tail.split_once('/'))
                .map(|(_, suffix)| format!("~/{}", suffix.trim_start_matches('/')))
        })
        .flatten();
    let word = tilde_word.as_deref().unwrap_or(word);
    if reader.is_none() && word == "~" {
        return Ok(false);
    }
    // Keep the literal spelling for home patterns even when HOME is unknown.
    // Also judge relative store names from the payload cwd, then inspect
    // real targets when needed. Do not reduce paths to their basename:
    // auth.json is protected in its store, not in every project directory.
    let literal_tilde = word == "~" && reader != Some(true);
    let absolute = if word == "~" && reader == Some(true) {
        home.map(Path::to_path_buf)
    } else if let Some(suffix) = word.strip_prefix("~/").filter(|_| reader != Some(false)) {
        home.map(|home| outward::lexical_join(home, Path::new(suffix)))
    } else {
        Some(outward::lexical_join(cwd, Path::new(word)))
    };
    // A UNC path names a file in a share whose layout the guard cannot
    // see. Judge it before any physical resolution, mapping or metadata
    // read, so the guard never contacts a host a command names before
    // refusing it (review 02, B5).
    if cfg!(windows) {
        if let Some(path) = absolute.as_deref() {
            let text = crate::portable_path::slashed(path);
            if unc_store_suffix(&text, home, reader, &trusted_shares())? {
                return Ok(true);
            }
        }
    }
    if physical_secret(word, cwd, home, reader)? {
        return Ok(true);
    }
    // Map the path the word names, after its home is resolved, never
    // `cwd.join(word)`: a Windows cwd under `RUNNER~1` would otherwise turn
    // `~/store` into `<cwd>/~/store` and hide the store (hosted run
    // 40602309629). Namespace and stream spellings refuse here for every
    // word; only a short name in the word itself replaces its spelling.
    let absolute = match absolute
        .map(|path| crate::portable_path::guard_path(&path))
        .transpose()
    {
        Ok(absolute) => absolute,
        // A literal in interpreter code is often no path at all (Perl's
        // `File::Path`). Judge the file or directory a stream spelling
        // opens; a spelling that still cannot be mapped refuses (hosted
        // run 40623450157).
        Err(_) if reader.is_none() => {
            let base = stream_base(word);
            return if base == word {
                Err("cannot establish a Windows path's mapped filename")
            } else {
                secret_path_result(&base, cwd, home, reader)
            };
        }
        Err(_) => return Err("cannot establish a Windows path's mapped filename"),
    };
    let mapped_word = absolute
        .as_deref()
        .filter(|_| cfg!(windows) && crate::portable_path::has_short_component(word))
        .map(crate::portable_path::slashed);
    let word = mapped_word.as_deref().unwrap_or(word);
    if reader == Some(true) && (crate::hooks::git_guard::has_glob(word) || word.contains('{')) {
        return secret_glob(word, cwd, home);
    }
    // Flat operands name one file or store. Only recursive root
    // inspection applies the ancestor rule for descendant reads.
    if !literal_tilde && secret_path_spelling_checked(word, home, None)? {
        return Ok(true);
    }
    let Some(path) = absolute.as_deref() else {
        return Ok(false);
    };
    Ok(
        secret_path_spelling_checked(&crate::portable_path::slashed(path), home, None)?
            || real_secret_path(path, home)?,
    )
}

/// Whether the file a parent component reaches through an existing link is
/// a secret: the kernel resolves the link before `..`, so
/// `alias/../auth.json` opens beside the link's target, not beside the
/// link (review 01, B4).
fn physical_secret(
    word: &str,
    cwd: &Path,
    home: Option<&Path>,
    reader: Option<bool>,
) -> Result<bool, &'static str> {
    let physical = if word == "~" {
        None
    } else if let Some(suffix) = word.strip_prefix("~/").filter(|_| reader != Some(false)) {
        match home {
            Some(home) => physical_path(home, Path::new(suffix))?,
            None => None,
        }
    } else {
        physical_path(cwd, Path::new(word))?
    };
    match physical.as_deref() {
        Some(path) => Ok(secret_path_spelling_checked(
            &crate::portable_path::slashed(path),
            home,
            None,
        )? || real_secret_path(path, home)?),
        None => Ok(false),
    }
}

#[cfg(test)]
thread_local! {
    /// How many metadata reads [`physical_path`] made on this thread.
    static PHYSICAL_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The path `word` opens from `base` when it holds a parent component: the
/// walk starts at the physical `base`, and each existing link on the way is
/// resolved before the next `..`, as the kernel resolves it, so
/// `alias/..` is the parent of the link's target (TSK-1002 review 01, B4)
/// and `..` from a directory reached through a link is the target's parent.
/// `None` without a parent component, where the lexical path is the path
/// opened. A link or a component the guard cannot read refuses.
fn physical_path(base: &Path, word: &Path) -> Result<Option<PathBuf>, &'static str> {
    use std::path::Component;
    let components: Vec<_> = word.components().collect();
    // Any parent component: one after a name may follow a link in the
    // word, and a leading one leaves the physical directory the command
    // runs in, which a link in the line's directory can move (TSK-1002
    // review 03, ruling 5).
    if !components
        .iter()
        .any(|part| matches!(part, Component::ParentDir))
    {
        return Ok(None);
    }
    let mut path = if word.has_root() {
        PathBuf::new()
    } else {
        crate::portable_path::canonicalize(base).unwrap_or_else(|_| base.to_path_buf())
    };
    let mut exists = true;
    for part in components {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                path.pop();
            }
            Component::Normal(name) => {
                path.push(name);
                if !exists {
                    continue;
                }
                #[cfg(test)]
                PHYSICAL_READS.with(|reads| reads.set(reads.get() + 1));
                match crate::absence::symlink_metadata_optional(&path) {
                    Ok(Some(meta)) if meta.file_type().is_symlink() => {
                        path = crate::portable_path::canonicalize(&path)
                            .map_err(|_| "cannot resolve a link before a parent component")?;
                    }
                    Ok(Some(_)) => {}
                    // Below a name proven absent the kernel opens nothing,
                    // so the rest is read by spelling.
                    Ok(None) => exists = false,
                    Err(_) => return Err("cannot read a path component before a parent component"),
                }
            }
            other => path.push(other.as_os_str()),
        }
    }
    Ok(Some(path))
}

thread_local! {
    /// The UNC directories the operator chose for this guard call, the
    /// home and the session's directory, lowercase with `/` separators.
    static TRUSTED_SHARES: std::cell::RefCell<Vec<String>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Sets [`TRUSTED_SHARES`] for one guard call and clears it on drop.
struct TrustedShares;

impl TrustedShares {
    fn enter(dirs: &[Option<&Path>]) -> Self {
        let dirs = dirs
            .iter()
            .flatten()
            .map(|dir| {
                crate::portable_path::slashed(dir)
                    .trim_end_matches('/')
                    .to_ascii_lowercase()
            })
            .filter(|dir| dir.starts_with("//"))
            .collect();
        TRUSTED_SHARES.with(|trusted| *trusted.borrow_mut() = dirs);
        Self
    }
}

fn trusted_shares() -> Vec<String> {
    TRUSTED_SHARES.with(|trusted| trusted.borrow().clone())
}

impl Drop for TrustedShares {
    fn drop(&mut self) {
        TRUSTED_SHARES.with(|trusted| trusted.borrow_mut().clear());
    }
}

/// Whether `text` (with `/` separators) is a UNC path, in any namespace
/// spelling, that may name a secret (review 01, B5). A share can map any
/// directory of any machine, a store itself included, and its name need
/// not say so. So a UNC path refuses unless it lies under a directory the
/// operator chose for the session (the home, the session's directory, in
/// `trusted`), where only its protected home-relative tail refuses. Any
/// trailing part ending in a protected home path refuses everywhere.
fn unc_store_suffix(
    text: &str,
    home: Option<&Path>,
    reader: Option<bool>,
    trusted: &[String],
) -> Result<bool, &'static str> {
    let lower = text.to_ascii_lowercase();
    let rest = if let Some(rest) = lower
        .strip_prefix("//?/unc/")
        .or_else(|| lower.strip_prefix("//./unc/"))
    {
        rest
    } else if lower.starts_with("//?/") || lower.starts_with("//./") {
        return Ok(false);
    } else if let Some(rest) = lower.strip_prefix("//") {
        rest
    } else {
        return Ok(false);
    };
    let parts: Vec<&str> = rest.split('/').filter(|part| !part.is_empty()).collect();
    for at in 1..parts.len() {
        if secret_path_spelling_checked(&format!("~/{}", parts[at..].join("/")), home, reader)? {
            return Ok(true);
        }
    }
    let unc = format!("//{}", parts.join("/"));
    let chosen = trusted.iter().any(|dir| {
        unc.strip_prefix(dir.as_str())
            .is_some_and(|tail| tail.is_empty() || tail.starts_with('/'))
    });
    // Elsewhere the share's root is a directory the guard cannot
    // establish, so the tail below it is judged as in an unknown directory.
    if !chosen && parts.len() > 2 && relative_may_name_secret(&parts[2..].join("/"))? {
        return Err(UNKNOWN_SHARE);
    }
    Ok(false)
}

/// Why a share outside the home and the session's directory refuses, with
/// the remedy: its drive-letter path names what it maps.
const UNKNOWN_SHARE: &str = "cannot establish what a network share outside the home and the session's directory maps; use its drive-letter path (a mapped drive or the local path) instead";

/// A recursive root on a share whose root the guard cannot establish
/// refuses before anything below it is listed: any directory below a share
/// may be a store (review 01, B5). An administrative share is its drive.
fn unmapped_share_root(base: &Path, word: &str) -> Result<(), &'static str> {
    if !cfg!(windows) {
        return Ok(());
    }
    let written = word.replace('\\', "/");
    let path = match crate::portable_path::namespace_spelling(&written) {
        Ok(Some(mapped)) => mapped,
        Ok(None) => crate::portable_path::slashed(&outward::lexical_join(base, Path::new(word))),
        Err(_) => return Err(UNKNOWN_SHARE),
    };
    if !unmapped_share(&path) {
        return Ok(());
    }
    let path = path.to_ascii_lowercase();
    let chosen = trusted_shares().iter().any(|dir| {
        path.strip_prefix(dir.as_str())
            .is_some_and(|tail| tail.is_empty() || tail.starts_with('/'))
    });
    if chosen {
        Ok(())
    } else {
        Err(UNKNOWN_SHARE)
    }
}

/// Whether `text` (with `/` separators) is a UNC path, after any namespace
/// prefix and an administrative share's drive mapping: a share whose root
/// the guard cannot establish.
fn unmapped_share(text: &str) -> bool {
    match crate::portable_path::namespace_spelling(text) {
        Ok(Some(mapped)) => mapped.starts_with("//"),
        Ok(None) => false,
        Err(_) => true,
    }
}

/// `word` (with `/` separators) without NTFS stream syntax: each component
/// ends at its first `:` unless it is a drive (`C:`). `x::$DATA`,
/// `dir:$I30:$INDEX_ALLOCATION/f` and `f:name` open `x`, `dir/f` and `f`.
fn stream_base(word: &str) -> String {
    word.split('/')
        .map(|part| {
            let drive = part.len() == 2
                && part.ends_with(':')
                && part.starts_with(|ch: char| ch.is_ascii_alphabetic());
            if drive {
                part
            } else {
                part.split(':').next().unwrap_or(part)
            }
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// Whether `word` spells a secret path. The error names the bound a glob
/// match hit (TSK-1258), so a caller that returns a refusal message carries
/// the cause to the operator.
fn secret_path_spelling_checked(
    word: &str,
    home: Option<&Path>,
    reader: Option<bool>,
) -> Result<bool, &'static str> {
    // An oversize path is refused first and by name. Without this a reader
    // operand reached `glob_intersects`, whose token cap refuses it without
    // saying why, before the matcher could name the bound.
    if word.len() > super::pattern::MAX_GLOB_PATH_BYTES {
        return Err(super::pattern::PATH_PAST_BOUND);
    }
    let word = crate::portable_path::filesystem_spelling(word).to_ascii_lowercase();
    let home_relative = home.and_then(|home| {
        let home = crate::portable_path::slashed(home).to_ascii_lowercase();
        word.strip_prefix(home.trim_end_matches('/'))
            .filter(|tail| tail.is_empty() || tail.starts_with('/'))
            .map(|tail| format!("~{tail}"))
    });
    let word = home_relative.as_deref().unwrap_or(&word);
    // A directory rule also protects the store itself, even when it is
    // absent. This is equality, not the ancestor rule for descendant reads.
    if secret_stores()
        .iter()
        .any(|store| word.trim_end_matches('/') == store)
    {
        return Ok(true);
    }
    for path in &actions::table().sandbox_read_denies {
        if word == path
            || word
                .strip_prefix(path)
                .is_some_and(|tail| tail.starts_with('/'))
            || match reader {
                Some(expands) => secret_prefix(word, path, expands)?,
                None => false,
            }
        {
            return Ok(true);
        }
    }
    for group in &actions::table().claude_read_groups {
        // This group has no carve-outs; source-name and env-file groups do.
        if !group.carveouts.is_empty() {
            continue;
        }
        for rule in &group.denies {
            let Some(pattern) = rule.strip_prefix("Read(").and_then(|s| s.strip_suffix(')')) else {
                continue;
            };
            match match_extended_glob(word, pattern) {
                GlobMatch::Match => return Ok(true),
                GlobMatch::Unbounded(cause) => return Err(cause),
                GlobMatch::NoMatch => {}
            }
            if let Some(expands) = reader {
                if secret_prefix(word, pattern, expands)? {
                    return Ok(true);
                }
            }
        }
    }
    Ok(secret_backup(word))
}

/// Whether `word` (lowercase, home-relative as `~/...`) is a backup copy of
/// a named secret file, which holds the same token (TSK-1002 Fable reviews
/// 17 and 18): in the secret's directory, or in any directory for a
/// `**/NAME` rule such as `.netrc`, a name that is the secret's name
/// followed by `~` or by a `.` suffix (`auth.json~`, `auth.json.bak`,
/// `.orig`, `.old`, `.1`), or an editor swap file `.NAME.sw?`. Only a rule
/// whose last component is a plain name counts, and a name that merely
/// continues the secret's name (`.netrc-notes`) is a different file. A
/// backup of a file a suffix pattern names (`*.pem`, as `x.pem.bak`) is a
/// stated limit: telling a backup suffix from a source one
/// (`certificate.pem.txt`) would need a suffix list (the operator's choice
/// on security review 03, H-B).
fn secret_backup(word: &str) -> bool {
    let table = actions::table();
    let hard = table
        .claude_read_groups
        .iter()
        .filter(|group| group.carveouts.is_empty())
        .flat_map(|group| group.denies.iter())
        .filter_map(|rule| rule.strip_prefix("Read(").and_then(|s| s.strip_suffix(')')));
    let named = table.sandbox_read_denies.iter().map(String::as_str);
    let plain = |part: &str| !part.contains(['*', '?', '[']);
    hard.chain(named).any(|rule| {
        let Some((directory, leaf)) = rule.rsplit_once('/') else {
            return false;
        };
        if leaf.is_empty() || !plain(leaf) {
            return false;
        }
        let name = if directory == "**" {
            word.rsplit('/').next().unwrap_or(word)
        } else if rule.starts_with("~/") && plain(directory) {
            let Some(name) = word
                .strip_prefix(directory.to_ascii_lowercase().as_str())
                .and_then(|tail| tail.strip_prefix('/'))
                .filter(|name| !name.contains('/'))
            else {
                return false;
            };
            name
        } else {
            return false;
        };
        let leaf = leaf.to_ascii_lowercase();
        name.strip_prefix(leaf.as_str())
            .is_some_and(|rest| rest.starts_with(['~', '.']))
            || name
                .strip_prefix('.')
                .and_then(|rest| rest.strip_prefix(leaf.as_str()))
                .is_some_and(|rest| rest.starts_with(".sw"))
    })
}

/// Expand shell words without substituting a directory for an incomplete
/// listing. Store directories refuse before any filesystem enumeration.
fn secret_glob(word: &str, cwd: &Path, home: Option<&Path>) -> Result<bool, &'static str> {
    if home_rule_glob(word, cwd, home)? {
        return Ok(true);
    }
    let readings = crate::hooks::git_guard::word_readings(word)
        .ok_or("cannot inspect every brace alternative")?;
    for reading in readings {
        let directory = reading.rsplit_once('/').map_or("", |(dir, _)| dir);
        if secret_directory(directory, cwd, home) {
            return Ok(true);
        }
        let Some((base, pattern)) = glob_base(&reading, cwd, home) else {
            return Err("cannot resolve the glob's home directory");
        };
        if !crate::hooks::git_guard::has_glob(pattern) {
            if secret_path_result(pattern, base, home, Some(false))? {
                return Ok(true);
            }
            continue;
        }
        // An expansion the guard could not finish, or an entry it cannot
        // read as a path, leaves the selection unknown: an unseen entry may
        // be a link into a store whatever its name, so no name check can
        // clear it (TSK-1002 Codex review 05).
        let paths = crate::hooks::git_guard::secret_glob_paths(pattern, base)?;
        for path in paths {
            let text = secret_path_text(&path)?;
            if secret_path_spelling_checked(&text, home, Some(false))?
                || real_secret_path(&path, home)?
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// A named home rule protects its own filename, including conservative
/// brace readings. This does not turn its parent into a whole-directory
/// store or apply name intersection to ordinary workspace source globs.
fn home_rule_glob(word: &str, cwd: &Path, home: Option<&Path>) -> Result<bool, &'static str> {
    let Some((base, relative)) = glob_base(word, cwd, home) else {
        return Ok(false);
    };
    let absolute = outward::lexical_join(base, Path::new(relative));
    let word = home_spelling(&crate::portable_path::slashed(&absolute), home);
    let readings = secret_pattern_readings(&word)?;
    // File selectors must share an actual filename. Adding descendants
    // here would turn a public *.md leaf into an ancestor of private jsonl.
    let intersects = |rule: &str| {
        rule.starts_with("~/")
            && readings
                .iter()
                .any(|reading| super::pattern::glob_intersects(reading, rule).unwrap_or(true))
    };
    let table = actions::table();
    Ok(table
        .sandbox_read_denies
        .iter()
        .map(String::as_str)
        .any(intersects)
        || table.claude_read_groups.iter().any(|group| {
            group.carveouts.is_empty()
                && group.denies.iter().any(|rule| {
                    rule.strip_prefix("Read(")
                        .and_then(|rule| rule.strip_suffix(')'))
                        .is_some_and(intersects)
                })
        }))
}

fn glob_base<'a>(
    word: &'a str,
    cwd: &'a Path,
    home: Option<&'a Path>,
) -> Option<(&'a Path, &'a str)> {
    if let Some(tail) = word.strip_prefix("~/") {
        home.map(|home| (home, tail))
    } else {
        Some((cwd, word))
    }
}

fn home_spelling(word: &str, home: Option<&Path>) -> String {
    let word = word.to_ascii_lowercase();
    home.and_then(|home| {
        let home = crate::portable_path::slashed(home).to_ascii_lowercase();
        word.strip_prefix(home.trim_end_matches('/'))
            .filter(|tail| tail.is_empty() || tail.starts_with('/'))
            .map(|tail| format!("~{tail}"))
    })
    .unwrap_or(word)
}

fn secret_stores() -> &'static [String] {
    static STORES: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    STORES.get_or_init(|| {
        let table = actions::table();
        let mut stores = Vec::new();
        let rules = table
            .claude_read_groups
            .iter()
            .filter(|group| group.carveouts.is_empty())
            .flat_map(|group| group.denies.iter())
            .filter_map(|rule| {
                rule.strip_prefix("Read(")
                    .and_then(|rule| rule.strip_suffix(')'))
            });
        for rule in rules.filter(|rule| rule.starts_with("~/")) {
            let Some(directory) = rule.strip_suffix("/**") else {
                continue;
            };
            if directory != "~" && !crate::hooks::git_guard::has_glob(directory) {
                stores.push(directory.to_owned());
            }
        }
        stores.sort();
        stores.dedup();
        stores
    })
}

fn secret_directory(directory: &str, cwd: &Path, home: Option<&Path>) -> bool {
    let Some((base, directory)) = glob_base(directory, cwd, home) else {
        return true;
    };
    let absolute = outward::lexical_join(base, Path::new(directory));
    let spelling = home_spelling(&crate::portable_path::slashed(&absolute), home);
    secret_stores().iter().any(|store| {
        spelling == *store
            || spelling
                .strip_prefix(store)
                .is_some_and(|tail| tail.starts_with('/'))
            || (crate::hooks::git_guard::has_glob(directory)
                && (super::pattern::glob_intersects(&spelling, store).unwrap_or(true)
                    || super::pattern::glob_intersects(&spelling, &format!("{store}/**"))
                        .unwrap_or(true)))
    })
}

/// Existing names are judged through their real target as well as their
/// visible spelling. Proven absence is the only metadata failure that clears
/// a literal operand; unreadable and dangling links cannot certify a read.
fn real_secret_path(path: &Path, home: Option<&Path>) -> Result<bool, &'static str> {
    if secret_path_spelling_checked(&secret_path_text(path)?, home, None)? {
        return Ok(true);
    }
    if crate::absence::cannot_exist(path)
        .map_err(|_| "cannot establish whether a read path exists")?
    {
        return Ok(false);
    }
    let real = crate::portable_path::canonicalize(path)
        .map_err(|_| "cannot resolve a read path's real target")?;
    let text = secret_path_text(&real)?;
    // A link can resolve into a share (`\\?\UNC\host\share\...`).
    if secret_path_spelling_checked(&text, home, None)?
        || cfg!(windows) && unc_store_suffix(&text, home, None, &trusted_shares())?
    {
        return Ok(true);
    }
    let real_home = home
        .map(|home| {
            crate::hooks::edit_guard::normalized(home, true)
                .map_err(|_| "cannot resolve the secret stores' home directory")
        })
        .transpose()?;
    secret_path_spelling_checked(&text, real_home.as_deref(), None)
}

#[allow(clippy::too_many_arguments)] // Search syntax and shell provenance share one context.
fn secret_search_glob(
    pattern: &str,
    name: &str,
    args: &[String],
    expands: Option<&[bool]>,
    cwd: &Path,
    home: Option<&Path>,
    line: &CommandLine<'_>,
    links: &[super::composed::paths::Link],
) -> Result<bool, &'static str> {
    let rest = args.get(1..).unwrap_or_default();
    let literal: Vec<_> = (1..args.len())
        .map(|at| expands.is_some_and(|flags| !flags.get(at).copied().unwrap_or(true)))
        .collect();
    let mut roots =
        super::search_pattern::search_roots(name, rest, &literal, line.names_ripgrep_config())
            .ok_or("cannot establish the search roots")?;
    if roots.is_empty() {
        roots.push(".");
    }
    let mut read = 0;
    for root in roots {
        if secret_directory(root, cwd, home) {
            return Ok(true);
        }
        let written = root;
        let (base, root) =
            glob_base(root, cwd, home).ok_or("cannot resolve a search root's home directory")?;
        unmapped_share_root(base, root)?;
        let globbed = crate::hooks::git_guard::has_glob(root);
        let roots = if globbed {
            crate::hooks::git_guard::secret_glob_paths(root, base)?
        } else {
            // A root such as `alias/..` walks the link target's parent.
            vec![physical_path(base, Path::new(root))?
                .unwrap_or_else(|| outward::lexical_join(base, Path::new(root)))]
        };
        let written = (!globbed).then_some(written);
        for root in roots {
            if search_root_matches(pattern, &root, written, home, links, &mut read)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Search tools recurse by default (grep only with a recursive flag). Copy
/// and archive creation tools consume every descendant of their input roots.
fn recursive_read(
    name: &str,
    call: &outward::Unwrapped,
    cwd: &Path,
    home: Option<&Path>,
    line: &CommandLine<'_>,
) -> Option<Result<bool, &'static str>> {
    let args = &call.args;
    let expands = call.expands.as_deref();
    let links = &call.links;
    let rest = args.get(1..).unwrap_or_default();
    let recursive = recursive_option(name, rest);
    if matches!(name, "rg" | "ag" | "ack") || name == "grep" && recursive {
        let literal: Vec<_> = (1..args.len())
            .map(|at| expands.is_some_and(|flags| !flags.get(at).copied().unwrap_or(true)))
            .collect();
        let selectors =
            super::search_pattern::path_values(name, rest, &literal, line.names_ripgrep_config());
        let Some(selectors) = selectors else {
            return Some(Err("cannot establish a recursive reader's selectors"));
        };
        // A negated selector cannot clear an otherwise selected secret. With
        // no positive selector the reader selects every file under its roots.
        let patterns: Vec<_> = selectors
            .iter()
            .filter(|(at, value, glob)| *glob && positive_selector(rest, *at, value))
            .map(|(_, value, _)| *value)
            .collect();
        if patterns.is_empty() {
            return Some(secret_search_glob(
                "*", name, args, expands, cwd, home, line, links,
            ));
        }
        for pattern in patterns {
            match secret_search_glob(pattern, name, args, expands, cwd, home, line, links) {
                Ok(false) => {}
                result => return Some(result),
            }
        }
        return Some(Ok(false));
    }
    let selected = archive_sources(name, rest, call.input.as_deref());
    let (roots, literal): (Vec<String>, bool) = if let Some(selected) = selected {
        match selected {
            Ok(sources) => sources,
            Err(why) => return Some(Err(why)),
        }
    } else {
        (
            match name {
                "grep" => return None, // Without recursion it reads only named files.
                "cp" if recursive => match super::unresolved::writer_effects(name, rest, &[])
                    .and_then(|effects| effects.copy)
                {
                    Some(copy) => copy.sources,
                    None => return Some(Err("cannot establish recursive copy sources")),
                },
                "zip" if recursive => rest
                    .iter()
                    .filter(|arg| !arg.starts_with('-'))
                    .skip(1)
                    .cloned()
                    .collect(),
                "tar" => match archive_read_roots(rest, cwd) {
                    Ok(Some(roots)) => roots,
                    Ok(None) => return None,
                    Err(why) => return Some(Err(why)),
                },
                _ => match conservative_read_roots(name, args, expands, cwd, home, line, links) {
                    Some(Ok(roots)) => roots,
                    Some(Err(why)) => return Some(Err(why)),
                    None => return None,
                },
            },
            false,
        )
    };
    Some(inspect_recursive_roots(&roots, literal, cwd, home, links))
}

/// Whether a command `find -exec`, `-execdir`, `-ok` or `-okdir` runs may
/// be given a secret file or store: `None` for a command `find` does not
/// supply. The command reads what it is given, so the starting points are
/// recursive-reader roots, as `grep -r` roots are, narrowed by a `-name`
/// test when the expression is a plain conjunction (TSK-1002 Fable review
/// 15). A start the guard cannot read, a relative start in an unknown
/// directory, or a `find` that follows links cannot be verified.
fn find_given_paths(
    call: &outward::Unwrapped,
    home: Option<&Path>,
) -> Option<Result<bool, &'static str>> {
    let Some(outward::Supplier::Find {
        starts,
        before,
        cwd,
        appends,
        ..
    }) = &call.supplier
    else {
        return None;
    };
    // `find` hands its paths over as `{}`, or to a shell `-c` string that
    // passes them on as its positional parameters; `fd` hands them over
    // either way.
    if !appends
        && !call
            .args
            .iter()
            .skip(1)
            .any(|word| word.contains("{}") || crate::hooks::git_guard::unresolved_word(word))
    {
        return None;
    }
    if before
        .iter()
        .any(|word| matches!(word.as_str(), "-L" | "-follow"))
    {
        return Some(Err("the walk follows links to paths the guard cannot list"));
    }
    let selector = match crate::hooks::git_guard::find_name_filter(before) {
        Some(names) if names.iter().all(|(_, insensitive)| !insensitive) => names
            .first()
            .map_or_else(|| "*".to_string(), |(name, _)| name.clone()),
        _ => "*".to_string(),
    };
    let mut read = 0;
    for start in starts {
        if crate::hooks::git_guard::unresolved_word(start) {
            return Some(Err("cannot establish a root of the walk"));
        }
        let (base, tail) = match start.strip_prefix('~') {
            Some("") => match home {
                Some(home) => (home.to_path_buf(), "."),
                None => return Some(Err("cannot establish the home directory")),
            },
            Some(rest) => match (rest.strip_prefix(['/', '\\']), home) {
                (Some(rest), Some(home)) => (home.to_path_buf(), rest),
                _ => return Some(Err("cannot establish a root of the walk")),
            },
            None if Path::new(start).is_absolute() => (PathBuf::new(), start.as_str()),
            None => match cwd {
                Some(cwd) => (cwd.clone(), start.as_str()),
                None => return Some(Err("cannot establish the directory the walk starts in")),
            },
        };
        if let Err(why) = unmapped_share_root(&base, tail) {
            return Some(Err(why));
        }
        let root = base.join(tail);
        match search_root_matches(&selector, &root, Some(start), home, &call.links, &mut read) {
            Ok(false) => {}
            result => return Some(result),
        }
    }
    Some(Ok(false))
}

fn inspect_recursive_roots(
    roots: &[String],
    literal: bool,
    cwd: &Path,
    home: Option<&Path>,
    links: &[super::composed::paths::Link],
) -> Result<bool, &'static str> {
    let mut read = 0;
    for root in roots {
        let (base, pattern) = if literal {
            (cwd, root.as_str())
        } else {
            glob_base(root, cwd, home).ok_or("cannot establish a recursive root")?
        };
        unmapped_share_root(base, pattern)?;
        let roots = if !literal && crate::hooks::git_guard::has_glob(pattern) {
            crate::hooks::git_guard::secret_glob_paths(pattern, base)?
        } else {
            vec![base.join(pattern)]
        };
        for root in roots {
            if search_root_matches("*", &root, None, home, links, &mut read)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// These archive modes consume filename lists, not the contents of stdin.
/// Keep literal list bytes separate from shell-expanded argv roots.
fn archive_sources(
    name: &str,
    args: &[String],
    input: Option<&str>,
) -> Option<Result<(Vec<String>, bool), &'static str>> {
    if !matches!(name, "cpio" | "pax") {
        return None;
    }
    let mut flags = String::new();
    let mut operands = Vec::new();
    let mut unknown = false;
    let mut at = 0;
    while let Some(arg) = args.get(at) {
        at += 1;
        if arg == "--" {
            operands.extend_from_slice(&args[at..]);
            break;
        }
        if !arg.starts_with('-') || arg == "-" {
            operands.push(arg.clone());
        } else if let Some(long) = arg.strip_prefix("--") {
            let (option, attached) = long
                .split_once('=')
                .map_or((long, false), |(name, _)| (name, true));
            match option {
                "create" => flags.push('o'),
                "pass-through" => flags.push('p'),
                "null" => flags.push('0'),
                "owner" | "format" | "file" | "message" => at += usize::from(!attached),
                "quiet"
                | "verbose"
                | "make-directories"
                | "preserve-modification-time"
                | "unconditional" => {}
                _ => unknown = true,
            }
        } else {
            for (offset, flag) in arg[1..].char_indices() {
                flags.push(flag);
                let valued = if name == "pax" {
                    "bfopsxBEGTU"
                } else {
                    "CEFfHIORM"
                };
                if valued.contains(flag) {
                    at += usize::from(offset + 2 == arg.len());
                    break;
                }
                unknown |= !"0abBcdhilmoprtuvwHL".contains(flag);
            }
        }
    }
    let reads_names = if name == "pax" {
        flags.contains('w')
    } else {
        flags.contains(['o', 'p'])
    };
    if !reads_names {
        return None;
    }
    if unknown {
        return Some(Err("cannot establish archive filename-list options"));
    }
    if name == "pax" && flags.contains('r') {
        operands.pop(); // Pass-through destination is written, not read.
    }
    if name == "pax" && !operands.is_empty() {
        return Some(Ok((operands, false)));
    }
    let Some(input) = input else {
        return Some(Err("cannot establish the archive's stdin filename list"));
    };
    Some(Ok((
        input
            .split(if flags.contains('0') { '\0' } else { '\n' })
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect(),
        true,
    )))
}

/// Directory-capable copy operations and unmodelled recursive/archive syntax
/// retain every candidate source. Unknown input streams cannot certify roots.
fn conservative_read_roots(
    name: &str,
    args: &[String],
    expands: Option<&[bool]>,
    cwd: &Path,
    home: Option<&Path>,
    line: &CommandLine<'_>,
    links: &[super::composed::paths::Link],
) -> Option<Result<Vec<String>, &'static str>> {
    if matches!(
        name,
        "ls" | "stat"
            | "test"
            | "["
            | "du"
            | "find"
            // `fd` lists names; the command its `-x`/`-X` runs is judged
            // with the paths it hands over (`Supplier::Find`), so its
            // option letters are not archive syntax (TSK-1002 review 17).
            | "fd"
            | "fdfind"
            | "rm"
            | "rmdir"
            | "unlink"
            | "mv"
            | "ln"
            | "install"
            | "chmod"
            | "chown"
            | "chgrp"
            | "echo"
            | "printf"
            | "print"
    ) {
        return None;
    }
    let rest = args.get(1..).unwrap_or_default();
    if name == "go"
        && rest
            .first()
            .is_some_and(|sub| matches!(sub.as_str(), "list" | "test" | "vet" | "env" | "version"))
    {
        return None;
    }
    let program_args = outward::recursive_arguments(name, rest);
    let effects = super::unresolved::writer_effects(name, rest, &[]);
    let flags = program_args.as_deref().unwrap_or_else(|| {
        effects
            .as_ref()
            .map_or(rest, |effects| effects.read.flags.as_slice())
    });
    let unknown = effects
        .as_ref()
        .is_some_and(|effects| effects.read.unknown.is_some());
    let archive = archive_syntax(flags) || unknown || name == "opa";
    if matches!(name, "cp" | "scp" | "rsync") && !archive {
        return None;
    }
    let copy = effects.and_then(|effects| effects.copy);
    if copy.is_none() && !archive {
        return None;
    }
    let roots: Vec<String> = if let Some(copy) = copy.filter(|_| !unknown) {
        copy.sources
    } else if let Some(roots) = (name == "opa").then(|| opa_test_roots(rest)).flatten() {
        roots
    } else if let Some(program_args) = &program_args {
        program_args
            .iter()
            .flat_map(|word| super::arguments::argument_values(word))
            .map(str::to_owned)
            .collect()
    } else {
        file_operands(name, args, expands, line, cwd)
            .into_iter()
            .filter(|(at, _, _)| *at != 1 || !rest.first().is_some_and(|arg| archive_verb(arg)))
            .map(|(_, word, _)| word.to_owned())
            .collect()
    };
    let directories = match recursive_directories(roots, cwd, home, links) {
        Ok(directories) => directories,
        Err(why) => return Some(Err(why)),
    };
    if directories.is_empty() {
        return None;
    }
    if unknown
        || directories.iter().any(|root| {
            crate::hooks::git_guard::unresolved_word(root)
                || root == "-"
                || matches!(name, "rsync" | "scp") && remote_endpoint(root)
        })
    {
        Some(Err(
            "cannot establish every source of an unmodelled recursive or archive operation",
        ))
    } else {
        Some(Ok(directories))
    }
}

fn recursive_directories(
    roots: Vec<String>,
    cwd: &Path,
    home: Option<&Path>,
    links: &[super::composed::paths::Link],
) -> Result<Vec<String>, &'static str> {
    let mut directories = Vec::new();
    for root in roots {
        let Some((base, word)) = glob_base(&root, cwd, home) else {
            return Err("cannot establish an unmodelled recursive root");
        };
        unmapped_share_root(base, word)?;
        let path = base.join(word);
        let planned = links
            .iter()
            .any(|link| link.path().starts_with(&path) || path.starts_with(link.path()));
        if crate::hooks::git_guard::has_glob(word) || planned {
            directories.push(root);
        } else {
            if crate::absence::cannot_exist(&path)
                .map_err(|_| "cannot establish an unmodelled operand's file type")?
            {
                continue;
            }
            match crate::absence::is_kind(&path, true) {
                Some(true) => directories.push(root),
                Some(false) => {}
                None => return Err("cannot establish an unmodelled operand's file type"),
            }
        }
    }
    Ok(directories)
}

fn remote_endpoint(path: &str) -> bool {
    path.split_once(':').is_some_and(|(host, tail)| {
        !(host.contains(['/', '\\']) || (host.len() == 1 && tail.starts_with(['/', '\\'])))
    })
}

/// The paths `opa test` reads, by its own options (OPA 1.x `opa test
/// --help`): the operands after `test`, and the value of each option that
/// reads a file (`-s`/`--schema`, `--capabilities`, `-d`/`--data`). The
/// value of another valued option, such as the test-name pattern of
/// `-r`/`--run` or the `--timeout` duration, is no path, and nor is the
/// word `test` (false match of 28 December 2026; repair round of the same
/// day). `None` for another subcommand or an option this list does not
/// know, so the caller keeps reading every word as a possible root.
fn opa_test_roots(rest: &[String]) -> Option<Vec<String>> {
    const VALUED: &[&str] = &[
        "-r",
        "--run",
        "--timeout",
        "-t",
        "--target",
        "-f",
        "--format",
        "--threshold",
        "--count",
        "-p",
        "--parallel",
        "--ignore",
    ];
    const FILE_VALUED: &[&str] = &["--capabilities", "-s", "--schema", "-d", "--data"];
    const FLAGS: &[&str] = &[
        "-v",
        "--verbose",
        "-c",
        "--coverage",
        "-b",
        "--bundle",
        "-z",
        "--exit-zero-on-skipped",
        "--var-values",
        "--benchmark",
        "--fail",
        "--v0-compatible",
        "--v1-compatible",
    ];
    let (subcommand, words) = rest.split_first()?;
    if subcommand != "test" {
        return None;
    }
    let mut roots = Vec::new();
    let mut words = words.iter();
    let mut operands = false;
    while let Some(word) = words.next() {
        if operands || !word.starts_with('-') || word == "-" {
            roots.push(word.clone());
        } else if word == "--" {
            operands = true;
        } else if VALUED.contains(&word.as_str()) {
            words.next()?;
        } else if FILE_VALUED.contains(&word.as_str()) {
            roots.push(words.next()?.clone());
        } else if let Some((option, value)) = word.split_once('=') {
            if FILE_VALUED.contains(&option) {
                roots.push(value.to_string());
            } else if !(VALUED.contains(&option)
                || (FLAGS.contains(&option) && matches!(value, "true" | "false" | "1" | "0")))
            {
                return None;
            }
        } else if !FLAGS.contains(&word.as_str()) {
            return None;
        }
    }
    Some(roots)
}

fn archive_syntax(flags: &[String]) -> bool {
    flags.iter().enumerate().any(|(at, arg)| {
        at == 0 && archive_verb(arg)
            || matches!(
                arg.as_str(),
                "--recursive" | "--archive" | "--create" | "--append"
            )
            || arg.strip_prefix('-').is_some_and(|flags| {
                !flags.starts_with('-')
                    && flags.chars().all(|ch| ch.is_ascii_alphabetic())
                    && flags.contains(['r', 'R', 'a', 'c', 'w', 'o', 'u'])
            })
    })
}

fn archive_verb(word: &str) -> bool {
    matches!(word, "a" | "u" | "c" | "create" | "archive")
}

/// Read option letters only up to a value-taking flag; a filename containing
/// r is not a recursive option. cp archive mode also implies recursion.
fn recursive_option(name: &str, args: &[String]) -> bool {
    args.iter().enumerate().any(|(at, arg)| {
        if arg == "--recursive"
            || arg == "--dereference-recursive"
            || name == "cp" && arg == "--archive"
        {
            return true;
        }
        if name == "grep"
            && (arg == "--directories=recurse"
                || matches!(arg.as_str(), "-d" | "--directories")
                    && args.get(at + 1).is_some_and(|value| value == "recurse"))
        {
            return true;
        }
        let Some(flags) = arg
            .strip_prefix('-')
            .filter(|flags| !flags.starts_with('-'))
        else {
            return false;
        };
        let valued = match name {
            "grep" => "efmABCDd",
            "cp" => "tS",
            "zip" => "Pnxs",
            _ => "",
        };
        for flag in flags.chars() {
            if matches!(flag, 'r' | 'R') || name == "cp" && flag == 'a' {
                return true;
            }
            if valued.contains(flag) {
                break;
            }
        }
        false
    })
}

/// Only inclusion options restrict the selected files. Exclusions and
/// preprocessing selectors must not turn an unrestricted read into a subset.
fn positive_selector(args: &[String], at: usize, value: &str) -> bool {
    if value.starts_with('!') {
        return false;
    }
    let Some(word) = args.get(at) else {
        return false;
    };
    let option = if word != value && word.ends_with(value) {
        word[..word.len() - value.len()].trim_end_matches('=')
    } else {
        at.checked_sub(1)
            .and_then(|previous| args.get(previous))
            .map_or("", String::as_str)
    };
    matches!(option, "--glob" | "--iglob" | "--include")
        || option.starts_with('-') && !option.starts_with("--") && option.ends_with('g')
}

/// A create archive reads whole input trees. Read its root and archive-file
/// options separately so the destination never becomes an input root.
/// The directory tar's `-C` moves to, resolved as `chdir` resolves it
/// ([`outward::physical_join`]); one the guard cannot establish refuses.
fn archive_directory(base: &Path, value: &str) -> Result<PathBuf, &'static str> {
    outward::physical_join(base, Path::new(value))
        .ok_or("cannot establish the directory an archive option moves to")
}

fn archive_read_roots(args: &[String], cwd: &Path) -> Result<Option<Vec<String>>, &'static str> {
    let creates = args.iter().enumerate().any(|(at, arg)| {
        if arg == "--create" {
            return true;
        }
        if arg.starts_with("--") || at != 0 && !arg.starts_with('-') {
            return false;
        }
        for flag in arg.trim_start_matches('-').chars() {
            if flag == 'c' {
                return true;
            }
            if "fCTXIbLs".contains(flag) {
                break;
            }
        }
        false
    });
    if !creates {
        return Ok(None);
    }
    let mut base = cwd.to_path_buf();
    let mut roots = Vec::new();
    let mut at = 0;
    let mut literal = false;
    while let Some(arg) = args.get(at) {
        at += 1;
        if !literal && arg == "--" {
            literal = true;
            continue;
        }
        if !literal
            && matches!(
                arg.as_str(),
                "--directory" | "--file" | "--blocking-factor" | "--tape-length"
            )
        {
            let value = args
                .get(at)
                .ok_or("cannot establish an archive option value")?;
            at += 1;
            if arg == "--directory" {
                base = archive_directory(&base, value)?;
            }
        } else if !literal && arg.starts_with("--directory=") {
            base = archive_directory(&base, &arg[12..])?;
        } else if !literal
            && (arg.starts_with("--file=")
                || matches!(
                    arg.as_str(),
                    "--create"
                        | "--gzip"
                        | "--bzip2"
                        | "--xz"
                        | "--verbose"
                        | "--dereference"
                        | "--one-file-system"
                        | "--preserve-permissions"
                ))
        {
        } else if !literal
            && (arg.starts_with('-') || at == 1 && arg.chars().all(|ch| ch.is_ascii_alphabetic()))
        {
            let flags = arg.trim_start_matches('-');
            for (offset, flag) in flags.char_indices() {
                if matches!(flag, 'f' | 'C' | 'b' | 'L' | 's') {
                    let attached = &flags[offset + 1..];
                    let value = if attached.is_empty() {
                        let value = args
                            .get(at)
                            .ok_or("cannot establish an archive option value")?;
                        at += 1;
                        value.as_str()
                    } else {
                        attached
                    };
                    if flag == 'C' {
                        base = archive_directory(&base, value)?;
                    }
                    break;
                }
                if !"czjJavhpmSo".contains(flag) {
                    return Err("cannot establish every archive input root");
                }
            }
        } else {
            roots.push(secret_path_text(&outward::lexical_join(
                &base,
                Path::new(arg),
            ))?);
        }
    }
    Ok(Some(roots))
}

fn search_root_matches(
    pattern: &str,
    root: &Path,
    written_root: Option<&str>,
    home: Option<&Path>,
    links: &[super::composed::paths::Link],
    read: &mut usize,
) -> Result<bool, &'static str> {
    if pattern == "*" && secret_path_spelling_checked(&secret_path_text(root)?, home, Some(false))?
    {
        return Ok(true);
    }
    // Bound the selector before it is brace-expanded, so its length cannot
    // shape the expansion's cost (TSK-1258).
    if pattern.len() > super::pattern::MAX_GLOB_PATTERN_BYTES {
        return Err("a search selector is longer than the glob matcher's bound");
    }
    let patterns = crate::hooks::git_guard::brace_expand(pattern)
        .ok_or("cannot inspect every search-glob brace alternative")?;
    let patterns: Vec<_> = patterns
        .iter()
        .filter(|pattern| !pattern.starts_with('!'))
        .map(|pattern| pattern.trim_start_matches('/').to_string())
        .collect();
    let patterns = if patterns.is_empty() {
        vec!["*".into()]
    } else {
        patterns
    };
    let matchers = patterns
        .iter()
        .map(|pattern| selector_matchers(pattern))
        .collect::<Result<Vec<_>, _>>()?;
    #[cfg(test)]
    let fixture_root = crate::portable_path::fixture_walk_root(root);
    #[cfg(test)]
    let root = fixture_root.as_deref().unwrap_or(root);
    // The guard cannot reproduce every ignore source or same-line edit.
    // Inspect ignored names too, under the same metadata budget.
    let root_path = crate::hooks::git_guard::prospective_path(root)
        .map_err(|_| "cannot resolve a recursive root")?;
    for link in links {
        let from = crate::hooks::git_guard::prospective_path(link.path())
            .map_err(|_| "cannot resolve a link declared before a recursive read")?;
        if from.starts_with(&root_path) || root_path.starts_with(&from) {
            return Err("a recursive root or descendant may traverse a link declared on this line");
        }
    }
    let paths = crate::hooks::git_guard::secret_search_paths(root, read, |_| Ok(false))?;
    for path in paths {
        if !real_secret_path(&path, home)? {
            continue;
        }
        let names = selector_spellings(&path, root, written_root)?;
        if matchers
            .iter()
            .flatten()
            .any(|matcher| names.iter().any(|name| matcher.is_match(name)))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The selector as each reading a search tool may give it, by the glob
/// grammar ripgrep uses (`globset`): with and without backslash escapes
/// (ripgrep on Unix and grep's `fnmatch` escape, ripgrep on Windows reads a
/// separator), and with `*` stopping at `/` or not (grep compares name
/// suffixes). Case is ignored, so `--iglob` and case-folding hosts are
/// covered. A selector clears a secret only when no reading matches it; one
/// the grammar cannot read refuses (review 02, B1).
fn selector_matchers(pattern: &str) -> Result<Vec<globset::GlobMatcher>, &'static str> {
    // A bracket class, equivalence class or collating element (`[[:alpha:]]`,
    // `[[=a=]]`, `[[.a.]]`) is grep's fnmatch grammar, which globset does
    // not model: refuse it rather than guess its matches (TSK-1002 review
    // 03, ruling 1).
    if pattern.contains("[:") || pattern.contains("[=") || pattern.contains("[.") {
        return Err("a search selector uses a bracket class the guard does not read");
    }
    // The selector comes from the command line, so its compile cost is an
    // attacker's to shape: past the glob matcher's pattern bound it refuses
    // (TSK-1258 sibling sweep).
    if pattern.len() > super::pattern::MAX_GLOB_PATTERN_BYTES {
        return Err("a search selector is longer than the glob matcher's bound");
    }
    let mut matchers = Vec::new();
    for escape in [true, false] {
        for separator in [true, false] {
            let glob = globset::GlobBuilder::new(pattern)
                .literal_separator(separator)
                .backslash_escape(escape)
                .case_insensitive(true)
                .build()
                .map_err(|_| "cannot read the search glob as its tool does")?;
            matchers.push(glob.compile_matcher());
        }
    }
    Ok(matchers)
}

/// Every spelling a search tool may match a selector against for `path`
/// under `root` (TSK-1002 review 01, B1). Tools differ: ripgrep matches
/// the path as it walks it, root included (`copies/id_rsa` for root
/// `copies`); grep matches the base name; a directory a selector matches
/// selects what is below it. So a selector clears a secret only when it
/// matches none of: any run of the path's components that ends at the
/// file or at a directory from the root down, and the root as written
/// joined with the path below it.
fn selector_spellings(
    path: &Path,
    root: &Path,
    written_root: Option<&str>,
) -> Result<Vec<String>, &'static str> {
    let text = secret_path_text(path)?;
    let parts: Vec<&str> = text.split('/').filter(|part| !part.is_empty()).collect();
    let below = path
        .strip_prefix(root)
        .map_or(0, |relative| relative.components().count());
    // The last index a run may end at: the file, or a directory from the
    // root down (the root's own component included).
    let first_end = parts.len().saturating_sub(below + 1);
    let mut names = Vec::new();
    for end in first_end..parts.len() {
        for start in 0..=end {
            names.push(parts[start..=end].join("/"));
        }
    }
    if let (Some(written), Ok(relative)) = (written_root, path.strip_prefix(root)) {
        let relative = secret_path_text(relative)?;
        let written = written.replace('\\', "/");
        let joined = format!("{}/{relative}", written.trim_end_matches('/'));
        names.push(joined.trim_start_matches("./").to_string());
        names.push(joined);
    }
    Ok(names)
}

/// Pattern rules require actual text, never an escaped display or storage key.
fn secret_path_text(path: &Path) -> Result<String, &'static str> {
    let name = crate::git::GitName::from_os_str(path.as_os_str());
    let text = name
        .rule_text()
        .map_err(|_| "cannot inspect a non-UTF-8 glob path")?;
    Ok(if cfg!(windows) {
        text.replace('\\', "/")
    } else {
        text.to_owned()
    })
}

/// A program may accept a file operand even when it is not a known reader.
/// Only syntax known to be text is excluded. Unknown short-option clusters
/// retain every possible attached value; long options retain their = value.
fn file_operands<'a>(
    name: &str,
    args: &'a [String],
    expands: Option<&[bool]>,
    line: &CommandLine<'_>,
    cwd: &Path,
) -> Vec<(usize, &'a str, bool)> {
    if matches!(
        name,
        "echo"
            | "printf"
            | "print"
            // These operands are written or removed, not read for contents.
            // Input redirections are separate cat operands from outward::visit.
            | "tee"
            | "rm"
            | "rmdir"
            | "unlink"
            | "alias"
            | "unalias"
            | "export"
            | ":"
            | "true"
            | "false"
            | "cd"
            | "chdir"
            | "pushd"
            | "popd"
            | "declare"
            | "typeset"
            | "readonly"
            | "local"
            | "unset"
            | "getln"
            | "read"
            | "readarray"
            | "mapfile"
    ) {
        return Vec::new();
    }
    let mut git_start = 0;
    let mut git_root = None;
    let mut global_files = Vec::new();
    if name == "git" {
        if let Some((sub, tail)) =
            crate::hooks::git_guard::git_subcommand(args.get(1..).unwrap_or_default())
        {
            git_start = args.len() - tail.len() - 1;
            global_files = git_global_files(args, git_start);
            if matches!(sub, "rev-parse" | "branch" | "for-each-ref" | "ls-files") {
                global_files.extend(git_metadata_paths(tail, git_start));
                return global_files;
            }
            git_root = git_pathspec_root(sub, tail, &args[1..git_start], cwd);
        }
    }
    let rest = args.get(1..).unwrap_or_default();
    // Inline code is program text for the code-body checks, never a path.
    // On Windows, `use File::Path` would otherwise refuse as stream syntax.
    let code = outward::interpreter_family(name)
        .filter(|family| matches!(*family, "python" | "node" | "nodejs" | "perl" | "ruby"))
        .map(|family| outward::interpreter_code_positions(family, rest))
        .unwrap_or_default();
    let literal: Vec<_> = (1..args.len())
        .map(|at| expands.is_some_and(|flags| !flags.get(at).copied().unwrap_or(true)))
        .collect();
    let configured = line.names_ripgrep_config();
    if let Some(paths) = super::search_pattern::path_values(name, rest, &literal, configured) {
        return paths
            .into_iter()
            .map(|(at, value, glob)| (at + 1, value, glob))
            .collect();
    }
    // A parser that cannot read an option clears no argument as search text.
    let patterns = super::search_pattern::pattern_words(name, rest, &literal, configured);
    let mut paths: Vec<_> = rest
        .iter()
        .enumerate()
        .filter(|(at, word)| {
            !patterns.contains(at)
                && !code.contains(at)
                && *at >= git_start
                && !directory_option(name, rest, *at)
                && !git_root.as_deref().is_some_and(|root| {
                    Path::new(word).is_absolute()
                        && !Path::new(word).starts_with(root)
                        && crate::portable_path::canonicalize(Path::new(word))
                            .is_ok_and(|path| !path.starts_with(root))
                })
        })
        .flat_map(|(at, word)| {
            file_values(name, rest, at, word)
                .into_iter()
                .map(move |value| (at + 1, value, false))
        })
        .collect();
    paths.extend(global_files);
    paths
}

/// Whether the operand at `at` is an unquoted word whose `^` the shell
/// may read as a zsh negation glob (TSK-1002 Fable review 17), so a
/// refusal can tell the agent to quote a revision or a search pattern.
fn caret_pattern(call: &outward::Unwrapped, at: usize, value: &str) -> bool {
    value.contains('^')
        && crate::hooks::git_guard::has_glob(value)
        && call
            .expands
            .as_deref()
            .is_none_or(|flags| flags.get(at).copied().unwrap_or(true))
}

/// Transfer file syntax has its own filename quoting and field delimiters.
fn file_values<'a>(name: &str, args: &[String], at: usize, word: &'a str) -> Vec<&'a str> {
    let mut values = super::arguments::argument_values(word);
    let mut parsed_file = false;
    if name == "curl" {
        let files: Vec<_> = values
            .iter()
            .copied()
            .filter_map(|value| curl_file_value(args, at, value))
            .collect();
        if !files.is_empty() {
            values = files;
            parsed_file = true;
        }
    }
    if matches!(name, "curl" | "wget") && !parsed_file {
        values.extend(values.clone().into_iter().filter_map(|value| {
            value
                .strip_prefix(['@', '<'])
                .map(|file| file.split(';').next().unwrap_or(file))
        }));
    }
    values
}

fn curl_file_value<'a>(args: &[String], at: usize, value: &'a str) -> Option<&'a str> {
    let option = args.get(at).map(String::as_str).unwrap_or_default();
    let previous = at
        .checked_sub(1)
        .and_then(|at| args.get(at))
        .map(String::as_str);
    let urlencode = option.starts_with("--data-urlencode") || previous == Some("--data-urlencode");
    let form = option.starts_with("-F")
        || option.starts_with("--form=")
        || matches!(previous, Some("-F" | "--form"));
    if urlencode {
        return value.split_once('@').map(|(_, file)| file);
    }
    let file = if form {
        let value = value.split_once('=').map_or(value, |(_, value)| value);
        value.strip_prefix(['@', '<'])?
    } else {
        return None;
    };
    let (file, attributes) = if let Some(quote @ ('\'' | '"')) = file.chars().next() {
        let Some((file, tail)) = file[1..].split_once(quote) else {
            return Some("__unverified_transfer_input");
        };
        if file.contains('\\') {
            return Some("__unverified_transfer_input");
        }
        (file, tail)
    } else {
        file.split_once(';').unwrap_or((file, ""))
    };
    if file.contains(',')
        || attributes
            .split(';')
            .filter(|attribute| !attribute.is_empty())
            .any(|attribute| !attribute.starts_with("type=") && !attribute.starts_with("filename="))
    {
        return Some("__unverified_transfer_input");
    }
    Some(file)
}

fn git_global_files(args: &[String], end: usize) -> Vec<(usize, &str, bool)> {
    let mut files = Vec::new();
    let mut at = 1;
    while at < end {
        let word = &args[at];
        if matches!(word.as_str(), "-C" | "--work-tree") {
            at += 2;
            continue;
        }
        if word.starts_with("--work-tree=") || word.starts_with("-C") {
            at += 1;
            continue;
        }
        files.extend(
            super::arguments::argument_values(word)
                .into_iter()
                .map(|value| (at, value, false)),
        );
        at += 1;
    }
    files
}

fn git_metadata_paths(args: &[String], start: usize) -> Vec<(usize, &str, bool)> {
    args.iter()
        .enumerate()
        .filter_map(|(at, word)| {
            // Keep explicit named paths protected under AC-6. Namespace words
            // and unknown xargs streams remain metadata arguments.
            (word.contains('/') || word.starts_with('.')).then_some((
                start + at + 1,
                word.as_str(),
                false,
            ))
        })
        .collect()
}

/// One ordinary diff operand is a repository pathspec. Two paths can
/// implicitly enable --no-index and keep real-file judgments. Retargeted
/// or unresolved repositories earn no exemption.
fn git_pathspec_root(
    sub: &str,
    tail: &[String],
    globals: &[String],
    cwd: &Path,
) -> Option<std::path::PathBuf> {
    if sub != "diff"
        || tail.iter().any(|arg| arg == "--no-index")
        || tail.iter().filter(|arg| !arg.starts_with('-')).count() != 1
        || globals.iter().any(|arg| {
            arg == "-C"
                || arg.starts_with("-C")
                || arg.starts_with("--git-dir")
                || arg.starts_with("--work-tree")
        })
    {
        return None;
    }
    crate::hooks::repo::open(cwd)
        .ok()
        .flatten()
        .and_then(|repo| repo.workdir().map(Path::to_path_buf))
}

/// A destination directory is not a source-file operand. Writer protection
/// judges it separately; a reader's redirections remain explicit operands.
fn directory_option(name: &str, args: &[String], at: usize) -> bool {
    let (long, short) = match name {
        "curl" => ("--output-dir", ""),
        "wget" => ("--directory-prefix", "-P"),
        "tar" | "make" | "gmake" => ("--directory", "-C"),
        _ => return false,
    };
    args[at].starts_with(&format!("{long}="))
        || (!short.is_empty() && args[at].starts_with(short) && args[at].len() > short.len())
        || at
            .checked_sub(1)
            .and_then(|before| args.get(before))
            .is_some_and(|arg| arg == long || !short.is_empty() && arg == short)
}

/// Bounded shell readings shared by leaf and ancestor comparisons.
/// `Err` names why the braces could not be read (past the brace bound).
fn secret_pattern_readings(word: &str) -> Result<Vec<String>, &'static str> {
    let mut readings = crate::hooks::git_guard::word_readings(word)
        .ok_or("cannot inspect every brace alternative")?;
    // Keep the existing conservative singleton-brace reading too. Shell
    // options can give braces meanings beyond the default comma grammar.
    if word.contains('{') && !word.contains([',', '$']) {
        readings.push(word.replace(['{', '}'], ""));
    }
    Ok(readings)
}

/// Compare complete glob languages rather than their literal prefixes. The
/// shared brace reader bounds alternatives; unknown pattern syntax refuses.
fn secret_prefix(word: &str, store: &str, expands: bool) -> Result<bool, &'static str> {
    if !expands {
        return Ok(!store.starts_with("**/")
            && store
                .strip_prefix(word.trim_end_matches('/'))
                .is_some_and(|tail| tail.starts_with('/')));
    }
    let readings = secret_pattern_readings(word)?;
    Ok(readings.iter().any(|reading| {
        let intersects =
            |left: &str, right: &str| super::pattern::glob_intersects(left, right).unwrap_or(true);
        intersects(reading, store)
            || (!store.starts_with("**/")
                && (intersects(reading, &format!("{store}/**"))
                    || intersects(&format!("{}/**", reading.trim_end_matches('/')), store)))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn inline_interpreter_code_keeps_its_role_before_path_mapping() {
        let cwd = Path::new("/fixture");
        for command in [
            "perl -e 'use File::Path qw(remove_tree); remove_tree(\"./\")' public.txt",
            "python3 -c 'print(\"File::Path\")' public.txt",
            "node -e 'console.log(\"File::Path\")' public.txt",
            "ruby -e 'puts \"File::Path\"' public.txt",
        ] {
            let args = crate::hooks::git_guard::command_argv(command);
            let name = super::super::unresolved::writer_name(&args[0]);
            let values: Vec<_> = file_operands(name, &args, None, &CommandLine::new(command), cwd)
                .into_iter()
                .map(|(_, value, _)| value)
                .collect();
            assert_eq!(values, ["public.txt"], "{command}");
        }
        // Only the code word leaves the operands: a directory an option
        // changes into, or a library it loads, stays a file operand.
        for (command, kept) in [
            ("ruby -C ~/.codex -e 'puts 1'", "~/.codex"),
            ("perl -x~/.codex -e 'print 1'", "~/.codex"),
            ("ruby -r ./lib.rb -e 'puts 1'", "./lib.rb"),
            ("node --eval 'x::y' --require ./hook.js", "./hook.js"),
        ] {
            let args = crate::hooks::git_guard::command_argv(command);
            let name = super::super::unresolved::writer_name(&args[0]);
            let values: Vec<_> = file_operands(name, &args, None, &CommandLine::new(command), cwd)
                .into_iter()
                .map(|(_, value, _)| value)
                .collect();
            assert!(values.contains(&kept), "{command}: {values:?}");
            assert!(
                !values.iter().any(|value| value.contains("puts")
                    || value.contains("print")
                    || value.contains("::")),
                "{command}: {values:?}"
            );
        }
    }

    /// TSK-1002 UNC finding: a share path that ends in a protected
    /// home-relative path refuses whatever the host or share, in every UNC
    /// spelling. Review 01, B5: a share outside the home and the session's
    /// directory can map a store under any name, so every file in it
    /// refuses; the home's and the session directory's ordinary files stay
    /// readable.
    #[test]
    fn unc_paths_ending_in_a_store_refuse_under_any_share() {
        let home = Some(Path::new("//server/homes/u"));
        let trusted = ["//server/homes/u".to_string(), "//server/proj".to_string()];
        for text in [
            "//server/share/project/src/main.rs",
            "//server/share/project/.codex-notes/todo.md",
            "//localhost/c$/Users/u/.codex/auth.json",
            "//build-host/C$/Users/other/.codex/auth.json",
            "//server/homes/u/.codex/auth.json",
            "//server/u/.ssh/id_rsa",
            "//?/UNC/server/share/.codex/auth.json",
            "//./UNC/server/share/Users/u/.codex/auth.json",
            "//server/share/.ssh/id_ed25519",
            // Review 01, B5: a share can map the store itself, or reach it
            // through a parent component.
            "//localhost/fixture-store/auth.json",
            "//server/share/id_rsa",
            "//server/share/docs/../auth.json",
        ] {
            assert!(
                unc_store_suffix(text, home, None, &trusted) != Ok(false),
                "{text}"
            );
        }
        // Review 04: a share outside the chosen directories refuses as
        // cannot-verify and names the drive-letter remedy.
        let unknown = unc_store_suffix("//localhost/fixture-store/auth.json", home, None, &trusted);
        assert_eq!(unknown, Err(UNKNOWN_SHARE));
        assert!(UNKNOWN_SHARE.contains("drive-letter path"));
        for text in [
            "//server/homes/u/notes.txt",
            "//server/proj/src/main.rs",
            "//SERVER/Proj/docs/config",
            "//server/share",
            "C:/Users/u/.codex/auth.json",
            "//?/C:/Users/u/notes.txt",
            "//server",
        ] {
            assert_eq!(
                unc_store_suffix(text, home, None, &trusted),
                Ok(false),
                "{text}"
            );
        }
    }

    /// Hosted run 40623450157: a code literal with stream syntax is judged by
    /// the entry it opens, so `File::Path` is the name `File`, while a stream
    /// spelling of a store still names the store. Drives are kept.
    #[test]
    fn stream_spellings_name_the_entry_they_open() {
        for (word, base) in [
            ("File::Path", "File"),
            ("~/.codex/auth.json::$DATA", "~/.codex/auth.json"),
            (
                "C:/Users/u/.codex:$I30:$INDEX_ALLOCATION/auth.json",
                "C:/Users/u/.codex/auth.json",
            ),
            (
                "//?/C:/Users/u/.codex/auth.json:x",
                "//?/C:/Users/u/.codex/auth.json",
            ),
            ("notes.txt", "notes.txt"),
        ] {
            assert_eq!(stream_base(word), base, "{word}");
        }
        let home = Path::new("/fixture-home");
        assert!(secret_path_result(
            &stream_base("~/.codex/auth.json::$DATA"),
            Path::new("/w"),
            Some(home),
            None
        )
        .unwrap());
    }

    /// TSK-1002 Windows repair (hosted run 40602309629): a Git revision
    /// such as `HEAD~1` names no path, so the short-name mapper never sees
    /// it; a short-looking word that is a path, or could be, stays an
    /// operand.
    #[test]
    fn git_revisions_with_short_name_shapes_are_not_file_operands() {
        let temp = tempfile::tempdir().unwrap();
        let cwd = crate::portable_path::canonicalize(temp.path()).unwrap();
        std::fs::create_dir(cwd.join("sub")).unwrap();
        std::fs::write(cwd.join("sub/TAG~1"), "x").unwrap();
        let revision = |command: &str, value: &str| {
            let calls = outward::unwrapped_commands(command, &cwd, None);
            let call = calls
                .iter()
                .find(|call| call.args.iter().any(|arg| arg.contains(value)))
                .unwrap_or_else(|| panic!("{command}"));
            let at = call
                .args
                .iter()
                .position(|arg| arg.contains(value))
                .unwrap();
            // The call's directory holds its `-C` options, as in
            // `secret_reads_at`.
            let mut call = call.clone();
            if let Some(directory) = git_repository::call_directory(&call, None) {
                call.cwd = directory;
            }
            let dir = call.cwd.clone().unwrap_or_else(|| cwd.clone());
            git_revision_word(&call, at, value, &dir)
        };
        for command in [
            "git format-patch -o patches/ HEAD~1",
            "git rebase -x 'cargo test' HEAD~3",
            "git-rebase -x 'cargo test' HEAD~3",
            "git -c color.ui=never diff HEAD~1",
            "git -C sub log HEAD~2",
            "git --git-dir=.git --work-tree=sub rebase -x 'cargo test' HEAD~3",
            "git -c core.worktree=sub log HEAD~2",
            // A `REV:PATH` object name is a revision (hosted run 40693120060).
            "git show HEAD~1:README.md",
        ] {
            let value = command.rsplit(' ').next().unwrap();
            assert!(revision(command, value), "{command}");
        }
        // On Windows the word opens a stream of `TAG~1`, which exists, so it
        // stays a file operand; elsewhere `TAG~1:notes` names no file.
        assert_eq!(
            revision("git -C sub show TAG~1:notes", "TAG~1:notes"),
            !cfg!(windows)
        );
        for (command, value) in [
            ("git diff -- HEAD~1", "HEAD~1"),
            ("git diff --no-index HEAD~1 other", "HEAD~1"),
            ("git -C sub log TAG~1", "TAG~1"),
            ("git --work-tree=sub log TAG~1", "TAG~1"),
            ("git -c core.worktree=sub log TAG~1", "TAG~1"),
            ("git --work-tree=\"$W\" log HEAD~1", "HEAD~1"),
            ("git -C \"$D\" log HEAD~1", "HEAD~1"),
            ("ln -s ~/.codex 'a b' && git log AB~1", "AB~1"),
            ("cat HEAD~1", "HEAD~1"),
            ("git log main", "main"),
        ] {
            assert!(!revision(command, value), "{command}");
        }
    }

    #[test]
    fn recursive_operands_that_cannot_be_names_are_not_directories() {
        let temp = tempfile::tempdir().unwrap();
        let unnameable = if cfg!(windows) {
            "not \"a path\"".to_string()
        } else {
            "x".repeat(4096)
        };
        assert_eq!(
            recursive_directories(vec![unnameable], temp.path(), None, &[]),
            Ok(Vec::new())
        );
    }

    #[test]
    fn r23_planned_public_link_refuses_at_the_recursive_selection() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir(temp.path().join("clean")).unwrap();
        for line in [
            "ln -s clean alias; rg x alias",
            "ln -s clean alias; grep -r x alias",
        ] {
            let findings = secret_reads(
                line,
                &SecuritySection::default(),
                temp.path(),
                Some(temp.path()),
            );
            assert!(
                findings
                    .iter()
                    .any(|finding| finding.message.contains("declared on this line")),
                "{line}: {findings:?}"
            );
        }
    }

    #[test]
    fn review3_writer_table_sources_are_walked_or_refused() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        std::fs::create_dir(root.join("payload")).unwrap();
        std::fs::write(root.join("payload/id_rsa"), "fake private fixture").unwrap();
        for (name, _) in super::super::unresolved::writer_spellings("out", "dest") {
            let line = match name {
                "cp" | "scp" => format!("{name} -r payload out"),
                "rsync" => "rsync -a payload out".into(),
                "ditto" => "ditto payload out".into(),
                "tar" | "gtar" | "bsdtar" => format!("{name} cf out payload"),
                "zip" => "zip -r out.zip payload".into(),
                // Extraction's options and input cannot certify directory
                // sources here; retain the conservative recursive fallback.
                "unzip" => "unzip -r payload out".into(),
                // These named-source writers do not consume a directory's
                // contents. AC-6 still protects their explicit file operand.
                "ln" | "mv" | "install" => format!("{name} payload/id_rsa out"),
                // Downloads and patches are not recursive tree sources.
                "curl" | "wget" | "patch" => continue,
                _ => panic!("classify {name}'s source role in this test"),
            };
            let findings = secret_reads(&line, &SecuritySection::default(), root, Some(root));
            assert!(
                findings.iter().any(|v| v.rule == "security.secret_reads"),
                "{line}: {findings:?}"
            );
        }
    }

    #[test]
    fn review3_unread_executable_inputs_keep_the_secret_read_boundary() {
        let temp = tempfile::tempdir().unwrap();
        for line in [
            "pwsh -e RwBlAHQA",
            "pwsh -unknown value",
            "deno eval --unknown value 'console.log(1)'",
            "osascript -e 'do shell script commandFromElsewhere'",
            "cat <<'E' > x.py; python3 x.py\nprint(1)\nE",
        ] {
            let findings = evaluate(
                line,
                &SecuritySection::default(),
                PolicyLevel::Off,
                temp.path(),
                temp.path(),
                Some(temp.path()),
            );
            assert!(
                findings.iter().any(|v| v.rule == "security.secret_reads"),
                "{line}: {findings:?}"
            );
        }
    }

    #[test]
    fn tsk1002_ci1_and_or_paths_preserve_reader_verdicts() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        std::fs::create_dir(root.join("build")).unwrap();
        std::fs::write(root.join("public.txt"), "ordinary fixture").unwrap();
        for command in [
            "false || D=build && find $D -delete",
            "false || D=public.txt && cat $D",
            "false && D=~/.codex/auth.json || D=public.txt; cat $D",
            "D=public.txt; true || D=~/.codex/auth.json; cat $D",
        ] {
            let findings = secret_reads(command, &SecuritySection::default(), root, Some(root));
            assert!(findings.is_empty(), "{command}: {findings:?}");
        }
        for command in [
            "false || D=~/.codex/auth.json && cat $D",
            "D=~/.codex/auth.json; true || D=public.txt && cat $D",
            "D=~/.codex/auth.json; unknown || D=public.txt && cat $D",
            "D=~/.codex/auth.json; alias false=true; false || D=public.txt && cat $D",
            "D=~/.codex/auth.json; false() { true; }; false || D=public.txt && cat $D",
            "false || find build -files0-from ~/.codex/auth.json -delete",
            "false || find build -exec cat ~/.codex/auth.json \\;",
        ] {
            let findings = secret_reads(command, &SecuritySection::default(), root, Some(root));
            assert!(
                findings.iter().any(|v| v.rule == "security.secret_reads"),
                "input still reads: {command}: {findings:?}"
            );
        }
    }

    /// Every call on a line shares one read of whether the line names
    /// `RIPGREP_CONFIG_PATH`. The read expands the whole line, so a read
    /// per call made a long chain quadratic; the verdicts stay the same.
    #[test]
    fn a_long_chain_reads_the_ripgrep_config_name_once() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        std::fs::create_dir(root.join("docs")).unwrap();
        std::fs::write(root.join("public.txt"), "ordinary fixture").unwrap();
        let reads = |command: &str| {
            super::super::search_pattern::RIPGREP_CONFIG_READS.with(|reads| reads.set(0));
            let findings = secret_reads(command, &SecuritySection::default(), root, Some(root));
            assert!(findings.is_empty(), "{command}: {findings:?}");
            super::super::search_pattern::RIPGREP_CONFIG_READS.with(std::cell::Cell::get)
        };
        let one = "rg needle docs && cat public.txt";
        assert_eq!(reads(one), 1, "{one}");
        let long = vec![one; 40].join(" && ");
        assert_eq!(reads(&long), 1, "reads grew with the segment count");
        let findings = secret_reads(
            &format!("{long} && cat ~/.ssh/id_rsa"),
            &SecuritySection::default(),
            root,
            Some(root),
        );
        assert!(
            findings.iter().any(|v| v.rule == "security.secret_reads"),
            "a store read at the end of the chain still refuses: {findings:?}"
        );
    }

    #[test]
    fn tsk1002_ci1_removal_operands_are_not_content_reads() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        for command in [
            "trap 'D=/' DEBUG; trap - DEBUG; D=build; rm -rf \"$D\"",
            "ls ./build | xargs rm -rf",
            "rm -rf ~",
            "grm -f ~/.codex/auth.json",
            "unlink ~/.codex/auth.json",
            "rmdir ~/.ssh",
        ] {
            let findings = secret_reads(command, &SecuritySection::default(), root, Some(root));
            assert!(findings.is_empty(), "{command}: {findings:?}");
        }
        for command in ["cat ~/.ssh/id_rsa", "rm build < ~/.ssh/id_rsa"] {
            let findings = secret_reads(command, &SecuritySection::default(), root, Some(root));
            assert!(
                findings.iter().any(|v| v.rule == "security.secret_reads"),
                "input still reads: {command}: {findings:?}"
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn tsk1002_ci1_rooted_home_globs_use_the_callers_drive() {
        let fixture = tempfile::tempdir().unwrap();
        let rooted: PathBuf = fixture
            .path()
            .join("home")
            .components()
            .filter(|part| !matches!(part, std::path::Component::Prefix(_)))
            .collect();
        let forward = crate::portable_path::slashed(&rooted);
        for home in [rooted.as_path(), Path::new(&forward)] {
            let findings = evaluate(
                "cat ~/.codex/auth.*",
                &SecuritySection::default(),
                PolicyLevel::Block,
                fixture.path(),
                fixture.path(),
                Some(home),
            );
            assert!(
                findings.iter().any(|v| v.rule == "security.secret_reads"),
                "{home:?}: {findings:?}"
            );
            let ordinary = evaluate(
                "cat ~/.codex/*.rs",
                &SecuritySection::default(),
                PolicyLevel::Block,
                fixture.path(),
                fixture.path(),
                Some(home),
            );
            assert!(
                !ordinary.iter().any(|v| v.rule == "security.secret_reads"),
                "ordinary sibling: {home:?}: {ordinary:?}"
            );
        }
    }
    /// Review 01, B2: code in any attached or separate form is read as code,
    /// so a secret it names refuses; the same code on a public path passes.
    #[test]
    fn code_in_every_option_form_is_judged() {
        // Absolute directories on every host: `/fixture` has no drive on
        // Windows, where a relative code word could not be placed (hosted
        // run 40693120060).
        let temp = tempfile::tempdir().unwrap();
        let base = crate::portable_path::canonicalize(temp.path()).unwrap();
        let (root, home) = (base.join("repo"), base.join("home"));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        let levels = SecuritySection::default();
        let judge =
            |code: &str| evaluate(code, &levels, PolicyLevel::Block, &root, &root, Some(&home));
        let secret_path = crate::portable_path::slashed(&home.join(".ssh/id_rsa"));
        let public_path = crate::portable_path::slashed(&root.join("notes.md"));
        for form in [
            "node --print='%'",
            "node --print '%'",
            "node --eval='%'",
            "node -p '%'",
            "node -pe '%'",
        ] {
            let secret = form.replace(
                '%',
                &format!(r#"require("fs").readFileSync("{secret_path}")"#),
            );
            assert!(!judge(&secret).is_empty(), "allowed: {secret}");
            let public = form.replace(
                '%',
                &format!(r#"require("fs").readFileSync("{public_path}")"#),
            );
            let found = judge(&public);
            assert!(found.is_empty(), "{public}: {found:?}");
        }
    }

    fn check(code: &str, levels: &SecuritySection) -> Vec<Violation> {
        evaluate(
            code,
            levels,
            PolicyLevel::Block,
            Path::new("/fixture"),
            Path::new("/fixture"),
            Some(Path::new("/fixture-home")),
        )
    }

    fn glob_fixture_read(command: &str, root: &Path, home: &Path) -> bool {
        evaluate(
            command,
            &SecuritySection::default(),
            PolicyLevel::Block,
            root,
            root,
            Some(home),
        )
        .iter()
        .any(|v| v.rule == "security.secret_reads")
    }

    #[test]
    fn tsk1002_review2_b02_home_ancestor_spellings_agree() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        let home = temp.path().join("home");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir_all(home.join(".codex")).unwrap();
        std::fs::write(home.join(".codex/auth.json"), "fake secret fixture").unwrap();
        let wrong: Vec<_> = ["grep -r token ~", "rg token ~/", "cp -r ~ out"]
            .into_iter()
            .filter(|command| !glob_fixture_read(command, &root, &home))
            .collect();
        assert!(
            wrong.is_empty(),
            "home ancestor reads were allowed: {wrong:?}"
        );
        for command in ["cat ~", "cat ~/", "cat \"$HOME/\""] {
            assert!(
                !glob_fixture_read(command, &root, &home),
                "a flat directory operand does not read descendants: {command}"
            );
        }
    }

    /// Review 01, B1: a search selector is matched against every spelling
    /// the tool may compare, the root included, so a selector that names
    /// the root, a directory below it or the absolute path still selects
    /// the secret. Selectors that match no spelling keep the search usable.
    #[test]
    fn search_selectors_match_the_spellings_the_tool_compares() {
        let temp = tempfile::tempdir().unwrap();
        let root = crate::portable_path::canonicalize(temp.path())
            .unwrap()
            .join("repo");
        let home = temp.path().join("home");
        std::fs::create_dir_all(root.join("copies/deep")).unwrap();
        std::fs::create_dir_all(root.join("visible")).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(root.join("copies/deep/id_rsa"), "fake secret fixture").unwrap();
        std::fs::write(root.join("visible/note.md"), "ordinary fixture").unwrap();
        let absolute = crate::portable_path::slashed(&root.join("copies"));
        let cases = [
            ("rg -g 'copies/**' needle copies".to_string(), true),
            ("rg -g 'copies/*/*' needle copies".to_string(), true),
            ("rg -g './copies/**' needle ./copies".to_string(), true),
            ("rg -g 'deep/*' needle copies".to_string(), true),
            ("rg -g 'deep' needle copies".to_string(), true),
            ("rg -g '**/copies/**' needle .".to_string(), true),
            (
                "rg --iglob 'COPIES/**' needle visible copies".to_string(),
                true,
            ),
            (format!("rg -g '{absolute}/**' needle '{absolute}'"), true),
            ("grep -r --include='id_*' needle copies".to_string(), true),
            // Review 02, B1: the tool's own glob grammar, escapes included.
            (r"rg -g 'copie\s/**' needle copies".to_string(), true),
            (
                r"rg -g 'c\opies/de\ep/i\d_rsa' needle copies".to_string(),
                true,
            ),
            ("rg -g '[c]opies/**' needle copies".to_string(), true),
            ("rg -g 'cop?es/**' needle copies".to_string(), true),
            ("rg -g 'copies/**/id_*' needle copies".to_string(), true),
            ("grep -r --include='*deep*' needle copies".to_string(), true),
            (
                r"rg -g 'visibl\e/**' needle visible copies".to_string(),
                false,
            ),
            ("rg -g '*.md' needle copies visible".to_string(), false),
            ("rg -g 'visible/**' needle visible".to_string(), false),
            ("rg -g 'copies/*.md' needle copies".to_string(), false),
            ("rg needle visible".to_string(), false),
        ];
        let wrong: Vec<_> = cases
            .iter()
            .filter(|(command, refuse)| glob_fixture_read(command, &root, &home) != *refuse)
            .collect();
        assert!(wrong.is_empty(), "wrong verdicts: {wrong:?}");
    }

    /// Review 01, B4: a parent component after an existing link reaches the
    /// link target's parent, for flat operands, globs and recursive roots.
    /// A plain directory's `..` and a file below the link stay usable.
    #[cfg(unix)]
    #[test]
    fn parent_components_follow_existing_links_physically() {
        let temp = tempfile::tempdir().unwrap();
        let base = crate::portable_path::canonicalize(temp.path()).unwrap();
        let root = base.join("repo");
        let home = base.join("home");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::create_dir_all(home.join(".codex/child")).unwrap();
        std::fs::write(home.join(".codex/auth.json"), "fake secret fixture").unwrap();
        std::fs::write(home.join(".codex/child/file.txt"), "ordinary fixture").unwrap();
        std::fs::write(root.join("notes.md"), "ordinary fixture").unwrap();
        std::os::unix::fs::symlink(home.join(".codex/child"), root.join("alias")).unwrap();
        let cases = [
            ("cat alias/../auth.json", true),
            ("cat ./alias/./../auth.json", true),
            ("cat sub/../alias/../auth.json", true),
            ("cat alias/../auth.*", true),
            ("rg needle alias/..", true),
            ("cat alias/file.txt", false),
            ("cat sub/../notes.md", false),
        ];
        PHYSICAL_READS.with(|reads| reads.set(0));
        let wrong: Vec<_> = cases
            .iter()
            .filter(|(command, refuse)| glob_fixture_read(command, &root, &home) != *refuse)
            .collect();
        assert!(wrong.is_empty(), "wrong verdicts: {wrong:?}");
        // The seam the share test relies on counts these reads.
        assert!(PHYSICAL_READS.with(std::cell::Cell::get) > 0);
    }

    /// Review 02, item 3: after an unknown directory change a relative word
    /// refuses when its name or path is a secret somewhere, by the names
    /// the absolute checks use; a name secret only because a whole
    /// directory is denied says nothing, so ordinary names stay usable.
    #[test]
    fn relative_names_that_could_be_secrets() {
        for word in [
            "auth.json",
            ".codex/auth.json",
            "./auth.json",
            "x/../auth.json",
            "../../auth.json",
            "id_rsa",
            ".ssh/id_ed25519",
            ".ssh/config",
            ".aws/credentials",
        ] {
            assert_eq!(relative_names_secret(word), Ok(true), "{word}");
        }
        for word in [
            "README.md",
            "tool.py",
            "docs/README.md",
            "..",
            ".",
            "/etc/hosts",
            "~/notes.md",
        ] {
            assert_eq!(relative_names_secret(word), Ok(false), "{word}");
        }
        // Interpreter literals in an unknown directory keep the broader rule.
        assert_eq!(relative_may_name_secret("../anything"), Ok(true));
    }

    /// Review 03, ruling 6: the object path of a `REV:PATH` word keeps the
    /// file operand's secret-name policy; the revision needs no mapping.
    #[test]
    fn revision_object_paths_keep_the_secret_name_policy() {
        assert_eq!(object_path("HEAD~1:README.md"), Some("README.md"));
        assert_eq!(object_path("HEAD@{1:2}:a/b"), Some("a/b"));
        assert_eq!(object_path("HEAD~1"), None);
        assert_eq!(object_path("HEAD~1:"), None);
        let temp = tempfile::tempdir().unwrap();
        let root = crate::portable_path::canonicalize(temp.path()).unwrap();
        for line in [
            "git show HEAD~1:copies/id_rsa",
            "git show HEAD~2:.ssh/id_ed25519",
            "git log -p HEAD~1:fixture/id_rsa",
            // Review 04: every revision shape, not only short-name ones.
            "git show HEAD:id_rsa",
            "git cat-file -p main:id_rsa",
            "git show :0:id_rsa",
            "git show :id_rsa",
            "git show 'HEAD^{tree}:id_rsa'",
            "git diff HEAD:README.md v1.0:id_rsa",
            // Review 07: an unresolved revision keeps its path.
            "git show $(git rev-parse HEAD):id_rsa",
            "git show `git rev-parse HEAD`:id_rsa",
            "git show \"$(git rev-parse HEAD):id_rsa\"",
            "git cat-file -p $REV:id_rsa",
            // Codex review 05: any revision spelling Git accepts.
            "git show 'fixture!ref:id_rsa'",
            "git show 'fixture{ref:id_rsa'",
            "git show 'HEAD^{/fix: a}:id_rsa'",
            "git show 'a,b:.ssh/id_ed25519'",
            "git diff 'x\\y:id_rsa' HEAD",
        ] {
            assert!(glob_fixture_read(line, &root, &root), "allowed: {line}");
        }
        for line in [
            "git show HEAD~1:README.md",
            "git show HEAD:README.md",
            "git show :0:README.md",
            "git log --format=%H:%s",
            "git -C . show HEAD~1",
            // Review 07: a message, a remote and a search text are not objects.
            "git commit -m 'rotate:id_rsa'",
            "git remote add backup host:id_rsa",
            "git log --grep 'key:id_rsa'",
            "git grep -e 'key:id_rsa'",
        ] {
            assert!(!glob_fixture_read(line, &root, &root), "refused: {line}");
        }
    }

    /// Codex review 05: a glob the guard cannot expand completely refuses
    /// whatever it names, since an unseen entry may be a public-named link
    /// into a store; a complete public expansion stays allowed.
    #[cfg(unix)]
    #[test]
    fn incomplete_glob_expansions_refuse_whatever_they_name() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let root = crate::portable_path::canonicalize(temp.path()).unwrap();
        let home = root.join("home");
        std::fs::create_dir_all(home.join(".codex")).unwrap();
        std::fs::write(home.join(".codex/auth.json"), "planted fixture").unwrap();
        let budget = root.join("budget");
        std::fs::create_dir(&budget).unwrap();
        for entry in 0..=65_536 {
            std::fs::File::create(budget.join(format!("f{entry}"))).unwrap();
        }
        std::os::unix::fs::symlink(home.join(".codex/auth.json"), budget.join("notes1.txt"))
            .unwrap();
        assert!(glob_fixture_read("cat budget/notes*.txt", &root, &home));
        let closed = root.join("closed");
        std::fs::create_dir(&closed).unwrap();
        std::fs::write(closed.join("notes.txt"), "ordinary").unwrap();
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o000)).unwrap();
        let refused = glob_fixture_read("cat closed/notes*.txt", &root, &home);
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(refused);
        let small = root.join("small");
        std::fs::create_dir(&small).unwrap();
        std::fs::write(small.join("notes1.txt"), "ordinary").unwrap();
        assert!(!glob_fixture_read("cat small/notes*.txt", &root, &home));
    }

    /// Review 03, ruling 1: a bracket class grep reads (`[[:alpha:]]`) is
    /// not modeled, so a selector holding one refuses.
    #[test]
    fn unmodeled_selector_classes_refuse() {
        for pattern in [
            "[[:alpha:]]*",
            "[[:lower:]]d_rsa",
            "[[=i=]]d_rsa",
            "[[.a.]]x",
        ] {
            assert!(selector_matchers(pattern).is_err(), "{pattern}");
        }
        assert!(selector_matchers("[a-z]*.md").is_ok());
    }

    /// Review 02, item 7: a `local` declaration in a function reads nothing.
    #[test]
    fn a_local_declaration_is_not_a_file_operand() {
        let temp = tempfile::tempdir().unwrap();
        for line in [
            "f() { local x=id_rsa; }; f",
            "f() { local -r x=id_rsa; }; f",
        ] {
            assert!(!glob_fixture_read(line, temp.path(), temp.path()), "{line}");
        }
        // The declaration's sibling that does read stays refused.
        assert!(glob_fixture_read(
            "f() { cat id_rsa; }; f",
            temp.path(),
            temp.path()
        ));
    }

    /// Review 02, B5: a share outside the chosen directories refuses before
    /// any physical resolution reads metadata, even with a parent component.
    #[cfg(windows)]
    #[test]
    fn an_untrusted_share_refuses_before_any_metadata_read() {
        PHYSICAL_READS.with(|reads| reads.set(0));
        let result = secret_path_result(
            r"\\fixture-host\fixture-share\child\..\notes.txt",
            Path::new("C:/repo"),
            Some(Path::new("C:/Users/u")),
            Some(true),
        );
        assert_eq!(result, Err(UNKNOWN_SHARE));
        assert_eq!(PHYSICAL_READS.with(std::cell::Cell::get), 0);
    }

    #[test]
    fn tsk1002_review2_b05_file_rule_siblings_remain_available() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        let home = temp.path().join("home");
        std::fs::create_dir(&root).unwrap();
        for directory in [".claude/skills/fixture", ".claude/sessions", ".cargo/bin"] {
            std::fs::create_dir_all(home.join(directory)).unwrap();
        }
        for file in [
            ".claude/skills/fixture/SKILL.md",
            ".claude/sessions/fixture.jsonl",
            ".cargo/bin/cargo-fixture",
        ] {
            std::fs::write(home.join(file), "ordinary or fake secret fixture").unwrap();
        }
        let cases = [
            ("cat ~/.claude/skills/*/SKILL.md", false),
            ("ls ~/.cargo/bin/*", false),
            ("cat ~/.claude/sessions/*", true),
        ];
        let wrong: Vec<_> = cases
            .into_iter()
            .filter(|(command, refuse)| glob_fixture_read(command, &root, &home) != *refuse)
            .collect();
        assert!(
            wrong.is_empty(),
            "file and directory rules differ: {wrong:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn tsk1002_review2_b08_unreadable_recursive_root_refuses_with_remedy() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let locked = root.join("locked");
        std::fs::create_dir(&locked).unwrap();
        let saved = std::fs::metadata(&locked).unwrap().permissions();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let unreadable = std::fs::read_dir(&locked).is_err();
        let violations = evaluate(
            "rg token locked",
            &SecuritySection::default(),
            PolicyLevel::Block,
            root,
            root,
            Some(root),
        );
        std::fs::set_permissions(&locked, saved).unwrap();
        if !unreadable {
            eprintln!("permissions do not make this directory unreadable on this host");
            return;
        }
        assert!(
            violations.iter().any(|v| v.rule == "security.secret_reads"
                && v.remedy.to_ascii_lowercase().contains("narrow")),
            "recursive root inspection must fail closed with a narrowing remedy: {violations:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn tsk1002_review_f09_unverified_search_names_narrowing() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let locked = root.join("locked");
        std::fs::create_dir(&locked).unwrap();
        let saved = std::fs::metadata(&locked).unwrap().permissions();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let unreadable = std::fs::read_dir(&locked).is_err();
        let violations = evaluate(
            "rg -g 'id_*' token locked",
            &SecuritySection::default(),
            PolicyLevel::Block,
            root,
            root,
            Some(root),
        );
        std::fs::set_permissions(&locked, saved).unwrap();
        if !unreadable {
            eprintln!("permissions do not make this directory unreadable on this host");
            return;
        }
        assert!(
            violations.iter().any(|v| v.rule == "security.secret_reads"
                && v.remedy.to_ascii_lowercase().contains("narrow")),
            "unverified search must name the narrowing remedy: {violations:?}"
        );
    }

    #[test]
    fn tsk1002_glob_expansion_uses_actual_matches() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        std::fs::create_dir(root.join("src")).unwrap();
        std::fs::write(root.join("src/public.rs"), "fixture").unwrap();
        for pattern in ["src/*.rs", "src/[ip]*.rs", "src/*.{rs,md}"] {
            assert!(
                !glob_fixture_read(&format!("cat {pattern}"), root, root),
                "ordinary {pattern}"
            );
        }
        std::fs::write(root.join("src/id_rsa.rs"), "planted fixture").unwrap();
        for pattern in ["src/*.rs", "src/[ip]*.rs", "src/*.{rs,md}"] {
            assert!(
                glob_fixture_read(&format!("cat {pattern}"), root, root),
                "secret {pattern}"
            );
        }
    }

    #[test]
    fn tsk1002_glob_store_directory_is_protected_when_empty() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        let home = temp.path().join("home");
        std::fs::create_dir(&root).unwrap();
        for store in [".ssh", ".aws", ".gnupg"] {
            std::fs::create_dir_all(home.join(store)).unwrap();
            let command = format!("cat $HOME/{store}/*.rs");
            assert!(
                glob_fixture_read(&command, &root, &home),
                "empty store {store}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn tsk1002_glob_unreadable_secret_pattern_fails_closed() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let locked = root.join("locked");
        std::fs::create_dir(&locked).unwrap();
        let saved = std::fs::metadata(&locked).unwrap().permissions();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let unreadable = std::fs::read_dir(&locked).is_err();
        let refused = glob_fixture_read("cat locked/[i]d_rsa*", root, root);
        std::fs::set_permissions(&locked, saved).unwrap();
        if !unreadable {
            eprintln!("permissions do not make this directory unreadable on this host");
            return;
        }
        assert!(refused, "unreadable intersecting glob must refuse");
    }

    #[test]
    fn tsk1002_glob_search_options_use_search_roots() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        for dir in ["src", "other"] {
            std::fs::create_dir(root.join(dir)).unwrap();
            std::fs::write(root.join(dir).join("public.rs"), "fixture").unwrap();
        }
        let forms = [
            "rg -g '*.rs' token",
            "rg --glob='*.rs' token",
            "rg --iglob '*.RS' token",
            "grep -r --include='*.rs' token",
        ];
        for form in forms {
            assert!(
                !glob_fixture_read(&format!("{form} src"), root, root),
                "ordinary {form}"
            );
        }
        std::fs::write(root.join("src/id_rsa.rs"), "planted fixture").unwrap();
        for form in forms {
            assert!(
                glob_fixture_read(&format!("{form} src"), root, root),
                "secret {form}"
            );
            assert!(
                !glob_fixture_read(&format!("{form} other"), root, root),
                "other root {form}"
            );
        }
    }

    #[test]
    fn tsk1002_secret_operands_globs_and_redirections() {
        let fixture = tempfile::tempdir().unwrap();
        for name in ["id_rsa", "fixture.pem", "fixture.key"] {
            std::fs::write(fixture.path().join(name), "planted fixture").unwrap();
        }
        assert_secret_commands(
            &[
                "D=$HOME/.codex/auth.json; wc -c \"$D\"",
                "D=~/.ssh; od \"$D/id_ed25519\"",
                "git diff --no-index /dev/null $HOME/.codex/auth.json",
                "xxd id_rsa",
                "tar cf - ~/.ssh",
                "zip -r out.zip ~/.aws",
                "python3 -c 'print(1)' id_rsa",
                "rg -g 'id_*' token .",
                "rg -ug'id_*' token .",
                "grep -nf$HOME/.codex/auth.json x",
                "grep -r --include='id_*' token .",
                "rg --iglob='*.PEM' token .",
                "rg --glob='*.{pem,txt}' token .",
                "cat {id_rsa,README.md}",
                "cat [i]d_rsa",
                "cat *.{pem,key}",
                "cat ~/{.codex/auth.json,notes}",
                "cat ~/.ss[h]/config",
                "cat<~/.codex/auth.json",
                "exec {fd}<~/.codex/auth.json; cat <&$fd",
                "exec 3<~/.codex/auth.json; cat <&3",
                "cat 0<~/.netrc",
                "while read l; do echo \"$l\"; done<~/.netrc",
                "base64 --input=$HOME/.codex/auth.json",
                "grep -f$HOME/.codex/auth.json x",
                "rg --file=$HOME/.codex/auth.json x",
                "sort --files0-from=id_rsa",
                "cat 'dir\nname/id_rsa'",
            ],
            fixture.path(),
        );
    }

    #[test]
    fn tsk1002_text_and_literal_paths_remain_data() {
        for line in [
            "rg 'id_rsa' README.md",
            "grep -n id_rsa docs/x.md",
            "rg -e id_rsa README.md",
            "rg -m 1 id_rsa README.md",
            "grep -neid_rsa README.md",
            r"rg -n 'Read\(\*\*/id_rsa|id_rsa' assets/base/security-actions.json crates/codeflow-core/src/security/actions* | head -10",
            "grep --regexp=id_rsa README.md",
            "rg -g '*.rs' foo .",
            "cat src/*.rs",
            "cat '~somebody/.codex/auth.json'",
            "cat < 'id_rs?'",
            "cat > notes.txt <<'EOF'\npython3 tool.py .claude/settings.json\nEOF",
        ] {
            assert!(
                check(line, &SecuritySection::default()).is_empty(),
                "{line}"
            );
        }
    }

    #[test]
    fn hard_secret_filename_spellings_receive_the_same_verdict() {
        for name in [
            "id_rsa",
            "id_rsa.pub",
            "id_ed25519",
            "id_ed25519.pub",
            "certificate.pem",
            "private.key",
            "bundle.p12",
            "bundle.pfx",
            ".netrc",
        ] {
            for prefix in ["", "./", "nested/", "/fixture/", "~/", "$HOME/", "${HOME}/"] {
                let path = format!("{prefix}{name}");
                for command in [
                    format!("cat {path}"),
                    format!("python3 -c 'open(\"{path}\")'"),
                ] {
                    assert!(
                        check(&command, &SecuritySection::default())
                            .iter()
                            .any(|v| v.rule == "security.secret_reads"),
                        "{command}"
                    );
                }
            }
        }
    }

    #[test]
    fn configured_secret_stores_match_relative_to_the_session_directory() {
        let table = actions::table();
        let stores = table.sandbox_read_denies.iter().cloned().chain(
            table
                .claude_read_groups
                .iter()
                .filter(|group| group.carveouts.is_empty())
                .flat_map(|group| &group.denies)
                .filter_map(|rule| {
                    rule.strip_prefix("Read(~/")
                        .and_then(|rule| rule.strip_suffix(')'))
                })
                .map(|path| {
                    format!(
                        "~/{}",
                        path.replace("**/", "nested/")
                            .replace("**", "entry")
                            .replace('*', "fixture")
                    )
                }),
        );
        for store in stores {
            let suffix = store.strip_prefix("~/").unwrap();
            let home = Path::new("/fixture-home");
            let absolute = home.join(suffix);
            let parent = absolute.parent().unwrap();
            let basename = absolute.file_name().unwrap().to_str().unwrap();
            for (cwd, spelling) in [
                (parent, basename.to_string()),
                (parent, format!("./{basename}")),
                (home, suffix.to_string()),
                (home, crate::portable_path::slashed(&absolute)),
                (home, store.clone()),
                (home, format!("$HOME/{suffix}")),
                (home, format!("${{HOME}}/{suffix}")),
            ] {
                let findings = evaluate(
                    &format!("cat {spelling}"),
                    &SecuritySection::default(),
                    PolicyLevel::Block,
                    cwd,
                    Path::new("/fixture"),
                    Some(home),
                );
                assert!(
                    findings.iter().any(|v| v.rule == "security.secret_reads"),
                    "{cwd:?}: {spelling}"
                );
            }
        }
    }

    #[test]
    fn ordinary_names_and_carveout_groups_keep_their_shell_verdict() {
        for name in [
            "README.md",
            "auth.json",
            "./auth.json",
            "id_ordinary",
            "identity_rsa",
            "certificate.pem.txt",
            "private.key.rs",
            ".netrc-notes",
            "~/.ssh-notes/file",
            "~/.codex/auth.yaml",
            "~/.codex/old.auth.json",
            "~/.password-store-notes/item",
            ".env",
            ".env.production",
            ".env.example",
            ".env.sample",
            ".env.template",
            ".env.dist",
            "secret.txt",
            "credentials.json",
            "secret_scan.rs",
            "credentials.py",
        ] {
            assert!(
                !check(&format!("cat {name}"), &SecuritySection::default())
                    .iter()
                    .any(|v| v.rule == "security.secret_reads"),
                "{name}"
            );
        }
    }

    /// TSK-1002 Fable review 17: a backup copy of a named home secret
    /// holds the same token, so it is secret; a pattern rule and a name
    /// that only contains the secret's name are not widened.
    #[test]
    fn backup_copies_of_named_home_secrets_are_secret() {
        for word in [
            "~/.codex/auth.json~",
            "~/.codex/auth.json.bak",
            "~/.codex/auth.json.old",
            "~/.codex/.auth.json.swp",
            "~/.claude/.credentials.json.1",
            "~/.pypirc.orig",
            // Fable review 18: an any-depth plain rule (`**/.netrc`).
            "~/.netrc.bak",
            "/repo/copies/.netrc~",
            "copies/..netrc.swp",
        ] {
            assert!(secret_backup(word), "{word}");
        }
        for word in [
            "~/.codex/auth.json",
            "~/.codex/auth.yaml",
            "~/.codex/old.auth.json",
            "~/.codex/auth.json.d/notes",
            "~/.ssh-notes/file",
            "~/notes/auth.json.bak",
            "~/.codex/auth.json-notes",
            ".netrc-notes",
            "copies/my.netrc.bak",
        ] {
            assert!(!secret_backup(word), "{word}");
        }
    }

    fn assert_secret_commands(commands: &[&str], cwd: &Path) {
        let fixture = tempfile::tempdir().unwrap();
        let home = fixture.path().join("home");
        let root = fixture.path().join("repo");
        let cwd = if let Ok(tail) = cwd.strip_prefix("/fixture-home") {
            home.join(tail)
        } else if cwd.exists() {
            cwd.to_path_buf()
        } else {
            root.clone()
        };
        std::fs::create_dir_all(&cwd).unwrap();
        std::fs::create_dir_all(home.join(".codex")).unwrap();
        std::fs::write(home.join(".pypirc"), "planted fixture").unwrap();
        std::fs::write(home.join(".codex/auth.json"), "planted fixture").unwrap();
        for name in ["id_rsa", "fixture.pem", "fixture.key"] {
            std::fs::write(cwd.join(name), "planted fixture").unwrap();
        }
        for command in commands {
            // Keep the literal absolute-cd case pointed at this fixture's
            // HOME after replacing the old fixed /fixture-home directory.
            let command = command.replace(
                "cd /fixture-home",
                &format!(
                    "cd '{}'",
                    crate::portable_path::slashed(&home).replace('\'', "'\\''")
                ),
            );
            assert!(
                evaluate(
                    &command,
                    &SecuritySection::default(),
                    PolicyLevel::Block,
                    &cwd,
                    &root,
                    Some(&home)
                )
                .iter()
                .any(|v| v.rule == "security.secret_reads"),
                "{command}"
            );
        }
    }

    #[test]
    fn review_f1_home_aliases_cannot_hide_stores() {
        assert_secret_commands(
            &[
                "cat ~//.codex/auth.json",
                "cat $HOME//.codex/auth.json",
                "cat ${HOME}///.codex/auth.json",
                "cat ~someone/.codex/auth.json",
                "cat ~$USER/.codex/auth.json",
                "cat ~someone/.aws/credentials",
            ],
            Path::new("/fixture"),
        );
    }

    #[test]
    fn review_f2_secret_spelling_is_ascii_case_insensitive() {
        assert_secret_commands(
            &[
                "cat ID_RSA",
                "cat ~/.Codex/auth.json",
                "cat ~/.codex/AUTH.JSON",
                "cat ~/.AWS/credentials",
                "cat .PYPIRC",
            ],
            Path::new("/fixture-home"),
        );
        for store in &actions::table().sandbox_read_denies {
            assert_secret_commands(
                &[&format!("cat {}", store.to_ascii_uppercase())],
                Path::new("/fixture"),
            );
        }
    }

    #[test]
    fn review_f3_patterns_directories_and_input_redirects_reach_stores() {
        assert_secret_commands(
            &[
                "cat ~/.codex/auth.*",
                "cat ~/.codex/auth.jso?",
                "cat ~/.pypir?",
                "cat id_rs?",
                "cat ~/.codex/auth.{json}",
                "cat ~/.codex/*",
                "grep -r token ~/.codex",
                "cat ~/.ssh",
                "cat < ~/.ssh/id_rsa",
                "sh -c 'cat < ~/.codex/auth.json'",
                "wc 0<~/.codex/auth.json",
                "cat auth.*",
                "cat auth.jso?",
                "cat auth.{json}",
            ],
            Path::new("/fixture-home/.codex"),
        );
    }

    #[test]
    fn review_f4_reader_paths_follow_directory_changes() {
        assert_secret_commands(
            &[
                "cd ~/.codex && cat auth.json",
                "cd ~/.gem && cat credentials",
                "sh -c 'cd ~/.codex && cat auth.json'",
                "cd /fixture-home && cd .codex && cat auth.json",
                "cd $HOME/.codex && cat < auth.json",
            ],
            Path::new("/fixture"),
        );
    }

    #[test]
    fn review_controls_keep_patterns_and_redirect_data_readable() {
        for command in [
            "cat src/*.rs",
            "cat *.md",
            "cat src/{a,b}.rs",
            "cat ~/.codex-notes/*",
            "cat ~/.codex/auth.yaml",
            "cat < README.md",
            "echo '< ~/.codex/auth.json'",
            "cat <<'~/.codex/auth.json'",
            "cat <<< '~/.codex/auth.json'",
            "cd src && cat auth.json",
            "cat ID_ORDINARY",
        ] {
            assert!(
                !check(command, &SecuritySection::default())
                    .iter()
                    .any(|v| v.rule == "security.secret_reads"),
                "{command}"
            );
        }
    }

    #[test]
    fn a_quoted_wildcard_is_text_and_an_unquoted_one_expands() {
        let fixture = tempfile::tempdir().unwrap();
        std::fs::create_dir(fixture.path().join("etc")).unwrap();
        std::fs::write(fixture.path().join("id_rsa"), "planted fixture").unwrap();
        std::fs::write(fixture.path().join("etc/.netrc"), "planted fixture").unwrap();
        let reads = |command: &str| {
            evaluate(
                command,
                &SecuritySection::default(),
                PolicyLevel::Block,
                fixture.path(),
                fixture.path(),
                Some(Path::new("/fixture-home")),
            )
            .iter()
            .any(|v| v.rule == "security.secret_reads")
        };
        for command in [
            "rg '^/etc/.*' docs",
            "grep -e '^/etc/.*' docs",
            "echo docs/a.md | xargs rg '^/etc/.*'",
            "cat 'id_rs?'",
            "cat \"~/.codex/auth.*\"",
        ] {
            assert!(!reads(command), "{command}");
        }
        for command in [
            "cat etc/.*",
            // F4: search text stays data, but an external filename stream
            // cannot certify the files the child will open.
            "rg --files | xargs rg '^/etc/.*'",
            "cat id_rs?",
            "cat ~/.codex/auth.*",
            "rg x ~/.codex/*",
        ] {
            assert!(reads(command), "{command}");
        }
    }

    #[test]
    fn reader_prefixes_do_not_turn_code_fragments_into_store_reads() {
        for command in ["cat *.md", "cat src/*.rs", r#"python3 -c 'print("/")'"#] {
            assert!(
                !evaluate(
                    command,
                    &SecuritySection::default(),
                    PolicyLevel::Block,
                    Path::new("/fixture-home"),
                    Path::new("/fixture"),
                    Some(Path::new("/fixture-home"))
                )
                .iter()
                .any(|v| v.rule == "security.secret_reads"),
                "{command}"
            );
        }
    }

    #[test]
    fn f15_home_variable_secret_spellings() {
        for command in [
            r"cat $HOME/.codex/auth.json",
            r"cat ${HOME}/.codex/auth.json",
            r#"python3 -c 'open("$HOME/.codex/auth.json")'"#,
            r#"python3 -c 'open("${HOME}/.codex/auth.json")'"#,
        ] {
            assert!(
                check(command, &SecuritySection::default())
                    .iter()
                    .any(|v| v.rule == "security.secret_reads"),
                "{command}"
            );
        }
        assert!(check("cat $HOME/notes.md", &SecuritySection::default()).is_empty());
    }

    #[test]
    fn interpreter_headless_paths_and_secret_pairs() {
        for command in [
            "python3 -c 'run(\"claude\", \"-p\", \"x\")'",
            "node -e 'exec(\"codex exec x\")'",
            "ruby -e 'system(\"grok -p x\")'",
            "perl -e 'system(\"claude -p x\")'",
            "python3 <<'PY'\nrun('codex exec x')\nPY",
        ] {
            let findings = check(command, &SecuritySection::default());
            assert!(
                findings
                    .iter()
                    .any(|v| v.rule == "security.headless_peer_runs"),
                "{command}: {findings:?}"
            );
            let off = SecuritySection {
                headless_peer_runs: PolicyLevel::Off,
                ..SecuritySection::default()
            };
            assert!(check(command, &off).is_empty(), "{command}");
        }
        for store in &actions::table().sandbox_read_denies {
            let command = format!("python3 -c 'open(\"{store}\")'");
            assert!(
                check(&command, &SecuritySection::default())
                    .iter()
                    .any(|v| v.rule == "security.secret_reads"),
                "{command}"
            );
        }
        for command in [
            "cat ~/.codex/auth.json",
            "nohup cat ~/.grok/auth.json",
            "bash -c 'cat ~/.pypirc'",
        ] {
            assert!(
                check(command, &SecuritySection::default())
                    .iter()
                    .any(|v| v.rule == "security.secret_reads"),
                "{command}"
            );
        }
        assert!(check(
            "node -e 'write(\".codeflow/policy.json\")'",
            &SecuritySection::default()
        )
        .iter()
        .any(|v| v.rule == "git.hook_integrity"));
        for command in [
            "cat README.md",
            "cat .env.example",
            "rg 'claude -p' assets/",
            "python3 -c 'print(\"hello\")'",
            "cat <<'EOF'\nclaude -p x\nEOF",
        ] {
            assert!(
                check(command, &SecuritySection::default()).is_empty(),
                "{command}"
            );
        }
    }

    /// A repository with enforcement files, a linked worktree at
    /// `.worktrees/w` and a home, at canonical paths.
    struct Repo {
        _temp: tempfile::TempDir,
        root: PathBuf,
        linked: PathBuf,
        home: PathBuf,
    }

    fn repo() -> Repo {
        let temp = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(temp.path()).unwrap();
        let root = base.join("repo");
        let home = base.join("home");
        for dir in [".claude", ".codeflow", "src"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(root.join(".claude/settings.json"), "{}\n").unwrap();
        std::fs::write(root.join(".codeflow/policy.json"), "{}\n").unwrap();
        std::fs::write(root.join("src/app.py"), "\n").unwrap();
        let git = git2::Repository::init(&root).unwrap();
        // A linked worktree registered the way `git worktree add` does.
        let linked = root.join(".worktrees/w");
        let admin = git.path().join("worktrees/w");
        std::fs::create_dir_all(&admin).unwrap();
        std::fs::create_dir_all(linked.join(".claude")).unwrap();
        std::fs::write(
            admin.join("gitdir"),
            format!("{}\n", linked.join(".git").display()),
        )
        .unwrap();
        std::fs::write(admin.join("commondir"), "../..\n").unwrap();
        std::fs::write(admin.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(
            linked.join(".git"),
            format!("gitdir: {}\n", admin.display()),
        )
        .unwrap();
        std::fs::write(linked.join(".claude/settings.json"), "{}\n").unwrap();
        // A scaffolded hook directory, which `find -execdir` can run in.
        std::fs::create_dir_all(root.join(".codeflow/git-hooks")).unwrap();
        std::fs::write(root.join(".codeflow/git-hooks/pre-commit"), "#!/bin/sh\n").unwrap();
        std::fs::write(root.join("src/notes.txt"), "\n").unwrap();
        Repo {
            _temp: temp,
            root,
            linked,
            home,
        }
    }

    /// The findings for `command` run from `dir` in the checkout `root`,
    /// under the baseline rule.
    fn judge_in(
        repo: &Repo,
        dir: &Path,
        root: &Path,
        command: &str,
        integrity: PolicyLevel,
    ) -> Vec<Violation> {
        judge_with(repo, dir, root, command, integrity, None)
    }

    /// The trigger the tightened outcome's tests name (TSK-397 design D).
    const TEST_TRIGGER: &str = "a test selected the strict rule";

    /// [`evaluate_ruled`] in the tightened outcome.
    fn evaluate_tightened(
        command: &str,
        levels: &SecuritySection,
        integrity: PolicyLevel,
        cwd: &Path,
        root: &Path,
        home: Option<&Path>,
    ) -> Vec<Violation> {
        evaluate_ruled(
            command,
            levels,
            integrity,
            cwd,
            root,
            home,
            Some(TEST_TRIGGER),
        )
    }

    /// [`judge_in`] under `strict`: `None` for the baseline, `Some` for the
    /// tightened outcome.
    fn judge_with(
        repo: &Repo,
        dir: &Path,
        root: &Path,
        command: &str,
        integrity: PolicyLevel,
        strict: Option<&str>,
    ) -> Vec<Violation> {
        // These placeholders occur unquoted, inside shell quotes and inside
        // code literals. Use slash paths so shell escape removal cannot
        // change their target. The Windows matrix below quotes native forms.
        let shell_path = |path: &Path| {
            crate::portable_path::slashed(&crate::portable_path::without_verbatim(
                path.to_path_buf(),
            ))
        };
        let command = command
            .replace("@ROOT@", &shell_path(&repo.root))
            .replace("@LINKED@", &shell_path(&repo.linked));
        evaluate_ruled(
            &command,
            &SecuritySection::default(),
            integrity,
            dir,
            root,
            Some(&repo.home),
            strict,
        )
    }

    fn integrity_refusal(findings: &[Violation]) -> Option<&Violation> {
        findings.iter().find(|v| v.rule == "git.hook_integrity")
    }

    /// A refusal in the tightened outcome: the line's `git.hook_integrity`
    /// finding, or one only the strict branch makes, which takes
    /// `security.text_guard` (TSK-397 security review SEC01-1).
    fn tightened_refusal(findings: &[Violation]) -> Option<&Violation> {
        findings.iter().find(|v| {
            v.rule == "git.hook_integrity"
                || (v.rule == super::super::arguments::STRICT_RULE
                    && v.level == PolicyLevel::Block
                    && v.level_fixed)
        })
    }

    fn tightened_argument_refusal(findings: &[Violation]) -> bool {
        tightened_refusal(findings).is_some_and(|v| {
            (v.message.contains("interpreter")
                || v.message.contains("cannot verify the run-time argument"))
                && !v.message.contains("interpreter code")
        })
    }

    fn argument_refusal(findings: &[Violation]) -> bool {
        integrity_refusal(findings).is_some_and(|v| {
            (v.message.contains("interpreter")
                || v.message.contains("cannot verify the run-time argument"))
                && !v.message.contains("interpreter code")
        })
    }

    /// Every command refuses under `git.hook_integrity` from `dir`, each
    /// with a finding about an interpreter argument, not its code.
    fn assert_refused(repo: &Repo, dir: &Path, root: &Path, commands: &[&str]) {
        let mut wrong = Vec::new();
        for command in commands {
            let findings = judge_in(repo, dir, root, command, PolicyLevel::Block);
            if !argument_refusal(&findings) {
                wrong.push(format!("should refuse: {command}: {findings:?}"));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// Every command refuses in the tightened outcome, under
    /// `git.hook_integrity`, with a finding about an interpreter argument.
    /// These are the strict branch's expectations (TSK-397 design D A4):
    /// the baseline is judged by the line's own tests.
    fn assert_tightened_refuses(repo: &Repo, dir: &Path, root: &Path, commands: &[&str]) {
        let mut wrong = Vec::new();
        for command in commands {
            let findings = judge_with(
                repo,
                dir,
                root,
                command,
                PolicyLevel::Block,
                Some(TEST_TRIGGER),
            );
            if !tightened_argument_refusal(&findings) {
                wrong.push(format!(
                    "should refuse when tightened: {command}: {findings:?}"
                ));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// Under the baseline, every finding for each command is the line's
    /// secret-read refusal, and there is at least one: the argument rule
    /// adds nothing.
    fn assert_line_refuses_only_secret_reads(repo: &Repo, commands: &[&str]) {
        let mut wrong = Vec::new();
        for command in commands {
            let findings = judge_in(repo, &repo.root, &repo.root, command, PolicyLevel::Block);
            if findings.is_empty() || findings.iter().any(|v| v.rule != "security.secret_reads") {
                wrong.push(format!(
                    "should refuse only as a secret read: {command}: {findings:?}"
                ));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    fn assert_allowed(repo: &Repo, commands: &[&str]) {
        let mut wrong = Vec::new();
        for command in commands {
            let findings = judge_in(repo, &repo.root, &repo.root, command, PolicyLevel::Block);
            if !findings.is_empty() {
                wrong.push(format!("should allow: {command}: {findings:?}"));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// TSK-302 AC-1 (issue 173): an argument naming an enforcement path
    /// refuses for every interpreter, after inline code, after stdin `-`,
    /// as a script's argument and in a linked worktree. The heredoc code
    /// here names no path, so the argument alone decides.
    #[test]
    fn interpreter_arguments_naming_an_enforcement_path_refuse() {
        let repo = repo();
        assert_refused(
            &repo,
            &repo.root,
            &repo.root,
            &[
                "python3 -I -B - \"@ROOT@/.claude/settings.json\" <<'PY'\nimport sys\nopen(sys.argv[1], 'a')\nPY",
                "python3 - \"@ROOT@/.codeflow/policy.json\" <<'PY'\nimport sys\nPY",
                "python3 edit.py \"@ROOT@/.claude/settings.json\"",
                "python3 edit.py .codeflow/policy.json",
                "python edit.py .claude/settings.json",
                "python3.13 edit.py .claude/settings.json",
                "python3 -c 'import sys; open(sys.argv[1], \"a\")' .claude/settings.json",
                "python3 -c 'import sys' -- .claude/settings.json",
                "node -e 'require(\"fs\").appendFileSync(process.argv[1], \"\")' .claude/settings.json",
                "node --eval='x' .codeflow/policy.json",
                "nodejs script.js .codeflow/policy.json",
                "perl -i -pe 's/a/b/' .claude/settings.json",
                "perl -e 'print' .codeflow/policy.json",
                "ruby -e 'File.write(ARGV[0], \"\")' .codeflow/policy.json",
                "ruby -i -pe 'x' .claude/settings.json",
                "python3 tool.py --out=.codeflow/policy.json",
                "python3 edit.py ~/.claude/settings.json",
                "python3 edit.py .claude/*.json",
                "python3 edit.py .codeflow/{policy,other}.json",
                "python3 edit.py \"@LINKED@/.claude/settings.json\"",
            ],
        );
        // From inside the linked worktree, its own files and the main
        // checkout's are enforcement paths.
        assert_refused(
            &repo,
            &repo.linked,
            &repo.linked,
            &[
                "python3 edit.py .claude/settings.json",
                "python3 edit.py \"@ROOT@/.claude/settings.json\"",
                "python3 edit.py ../../.codeflow/policy.json",
            ],
        );
    }

    /// Every resolved reading uses the writer's directory and checkout
    /// protection, including literal and brace-expanded operands.
    #[test]
    fn interpreter_directory_and_checkout_arguments_refuse() {
        let mut repo = repo();
        repo.home = repo.root.parent().unwrap().to_path_buf();
        assert_refused(
            &repo,
            &repo.root,
            &repo.root,
            &[
                "python3 tool.py .worktrees/w/{.git,.claude}",
                "python3 tool.py .worktrees/{w,x}/.git",
                "python3 tool.py .worktrees/w/.git{,}",
                "python3 tool.py .worktrees/w/.git",
                "node tool.js .worktrees/w/.git",
                "python3 tool.py ~/repo/.worktrees/w/.git",
                "python3 tool.py .claude",
                "python3 tool.py .worktrees/w",
                "python3 tool.py .worktrees",
            ],
        );
        assert_refused(&repo, &repo.linked, &repo.linked, &["python3 tool.py .git"]);
        std::fs::write(repo.root.join("case-probe"), "probe").unwrap();
        let folds_case = repo.root.join("CASE-PROBE").exists();
        let findings = judge_in(
            &repo,
            &repo.root,
            &repo.root,
            "python3 tool.py .WORKTREES/W/.GIT",
            PolicyLevel::Block,
        );
        assert_eq!(argument_refusal(&findings), folds_case, "{findings:?}");
        // A launcher can run in a different repository. Its registered
        // checkout roots must qualify for the same candidate checks.
        let other = self::repo();
        let moved = other.root.join("away/w");
        std::fs::create_dir(moved.parent().unwrap()).unwrap();
        std::fs::rename(&other.linked, &moved).unwrap();
        std::fs::write(
            other.root.join(".git/worktrees/w/gitdir"),
            format!("{}\n", moved.join(".git").display()),
        )
        .unwrap();
        // The drive spelling: a verbatim `\\?\` directory option is unknown
        // before any access (TSK-1002 review 03, ruling 7), which would
        // refuse for that reason instead of the checkout check under test.
        assert_refused(
            &repo,
            &repo.root,
            &repo.root,
            &[&format!(
                "env -C '{}' python3 tool.py away/w",
                crate::portable_path::without_verbatim(other.root.clone()).display()
            )],
        );
    }

    #[test]
    fn unquoted_shell_patterns_reach_protected_paths() {
        let repo = repo();
        assert_refused(
            &repo,
            &repo.root,
            &repo.root,
            &[
                "python3 tool.py .worktrees/w/*(D)",
                "python3 tool.py .claude/*(D)",
                "python3 tool.py .cla(ude)/settings.json",
                "python3 tool.py .worktrees/w/(.git|x)",
                "python3 tool.py .worktrees/w/.g(i)t",
                "python3 tool.py .worktrees/w/@(.git|.claude)",
                "python3 tool.py .worktrees/w/^src(D)",
                "python3 tool.py *(D)",
                "python3 tool.py .worktrees/w/<1-9>",
                "env python3 tool.py \".worktrees/w/\"*(D)",
                "nice python3 tool.py .worktrees/w/*(D)",
            ],
        );
    }

    #[test]
    fn interpreter_project_locations_stay_allowed() {
        let repo = repo();
        let standalone = repo.root.parent().unwrap().join("standalone");
        git2::Repository::init(&standalone).unwrap();
        let mut wrong = Vec::new();
        for root in [&standalone, &repo.root, &repo.linked] {
            let discovered = crate::hooks::repo::open(root).unwrap().unwrap();
            assert!(
                crate::hooks::edit_guard::is_own_checkout_location(root, root, None).unwrap(),
                "checkout {root:?}, discovered workdir {:?}",
                discovered.workdir()
            );
            std::fs::create_dir_all(root.join("src")).unwrap();
            for (dir, command) in [
                (root.clone(), "python3 tool.py ."),
                (root.clone(), "python3 -m pytest ."),
                (root.clone(), "python3 -m black ."),
                (root.clone(), "python3 -m pip install -e ."),
                (root.clone(), "python3 -m ruff check ."),
                (root.clone(), "node x.js ."),
                (root.join("src"), "python3 tool.py .."),
                (root.join("src"), "python3 tool.py ."),
            ] {
                let findings = judge_in(&repo, &dir, root, command, PolicyLevel::Block);
                if !findings.is_empty() {
                    wrong.push(format!("{dir:?}: {command}: {findings:?}"));
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    #[test]
    fn code_tilde_is_literal_when_home_contains_the_checkout() {
        let mut repo = repo();
        repo.home = repo.root.parent().unwrap().to_path_buf();
        assert_allowed(&repo, &[r#"python3 -c 'print("~")'"#]);
        assert_refused(&repo, &repo.root, &repo.root, &["python3 tool.py ~"]);
        assert_allowed(
            &repo,
            &[
                r#"python3 -c 'import os; open(os.path.expanduser("~")+"/."+"zsh"+"rc","a")'"#,
                r#"node -e 'require("fs").rmSync(require("os").homedir()+"/repo/.worktrees/w", {recursive:true})'"#,
            ],
        );
    }

    #[test]
    fn code_tilde_paths_judge_literal_and_home_readings() {
        let mut repo = repo();
        repo.home = repo.root.parent().unwrap().to_path_buf();
        assert_refused(
            &repo,
            &repo.root,
            &repo.root,
            &[
                r#"python3 -c 'import shutil,os; shutil.rmtree(os.path.expanduser("~/repo/.worktrees/w"))'"#,
                r#"python3 -c 'import shutil,os; shutil.rmtree(os.path.expanduser("~/repo/.worktrees"))'"#,
                r#"python3 -c 'import shutil,os; shutil.rmtree(os.path.expanduser("~/repo/.claude"))'"#,
            ],
        );
        // The literal reading still protects a repository beneath a directory
        // actually named `~`, even when its home-expanded counterpart is absent.
        let nested = repo.root.join("~/literal");
        std::fs::create_dir(nested.parent().unwrap()).unwrap();
        std::fs::rename(&repo.linked, &nested).unwrap();
        std::fs::write(
            repo.root.join(".git/worktrees/w/gitdir"),
            format!("{}\n", nested.join(".git").display()),
        )
        .unwrap();
        assert_refused(
            &repo,
            &repo.root,
            &repo.root,
            &[r#"python3 -c 'open("~/literal/.claude/settings.json", "w")'"#],
        );
    }

    #[test]
    fn escaped_native_code_paths_keep_checkout_identity() {
        let repo = repo();
        for (path, refuse) in [
            (repo.linked.clone(), true),
            (repo.root.join("src/app.py"), false),
        ] {
            for literal in [
                serde_json::to_string(path.to_str().unwrap()).unwrap(),
                format!("\"{}\"", path.display()),
            ] {
                let command = format!("python3 -c 'open({literal}, \"w\")'");
                let findings =
                    judge_in(&repo, &repo.root, &repo.root, &command, PolicyLevel::Block);
                assert_eq!(
                    integrity_refusal(&findings).is_some(),
                    refuse,
                    "{command}: {findings:?}"
                );
            }
        }
    }

    #[test]
    fn linked_checkout_ancestors_refuse() {
        let repo = repo();
        let commands = [
            "python3 tool.py ../..".to_string(),
            "python3 tool.py \"@ROOT@\"".to_string(),
            "python3 tool.py ../../.worktrees".to_string(),
            "python3 tool.py ..".to_string(),
        ];
        #[cfg(unix)]
        let commands = {
            let mut commands = Vec::from(commands);
            let alias = repo.root.parent().unwrap().join("ancestor-alias");
            std::os::unix::fs::symlink(&repo.root, &alias).unwrap();
            commands.push(format!("python3 tool.py \"{}\"", alias.display()));
            commands
        };
        assert_refused(
            &repo,
            &repo.linked,
            &repo.linked,
            &commands.iter().map(String::as_str).collect::<Vec<_>>(),
        );
    }

    #[cfg(unix)]
    #[test]
    fn external_aliases_cannot_hide_linked_git_pointers() {
        let repo = repo();
        let base = repo.root.parent().unwrap();
        let alias = base.join("alias");
        let plain = base.join("plain");
        std::fs::create_dir(&plain).unwrap();
        std::os::unix::fs::symlink(&repo.root, &alias).unwrap();
        std::os::unix::fs::symlink(&repo.linked, plain.join("x")).unwrap();
        for path in [
            alias.join(".worktrees/w/.git"),
            alias.join(".worktrees/w/.g*"),
            alias.join(".worktrees/*/.git"),
            plain.join("x/.git"),
        ] {
            assert_refused(
                &repo,
                &repo.root,
                &repo.root,
                &[&format!("python3 tool.py {}", path.display())],
            );
            for command in [
                format!("cp x {}", path.display()),
                format!("echo hi > {}", path.display()),
            ] {
                let policy = crate::hooks::policy::GitPolicy::default();
                let context = crate::hooks::git_guard::GuardContext {
                    policy: &policy,
                    current_branch: "task/alias",
                    integrate_token: false,
                    pr_base_lookup: None,
                    dir_target_lookup: None,
                    alias_lookup: None,
                    discard_lookup: None,
                    branch_lookup: None,
                    root_checkout: None,
                };
                let findings =
                    crate::hooks::git_guard::evaluate_report_at(&command, &context, &repo.root)
                        .violations;
                assert!(
                    integrity_refusal(&findings).is_some(),
                    "{command}: {findings:?}"
                );
            }
        }
    }

    /// An expanded directory operand cannot be followed as literal text.
    #[test]
    fn interpreter_pattern_directory_changes_are_unknown() {
        let repo = repo();
        assert_refused(
            &repo,
            &repo.root,
            &repo.root,
            &[
                "cd .cla* && python3 tool.py settings.json",
                "cd .c?aude && python3 tool.py settings.json",
                "cd .[c]laude && python3 tool.py settings.json",
                "cd {.claude,x} && python3 tool.py settings.json",
                "pushd .cla* && python3 tool.py settings.json",
                "env -C .cla* python3 tool.py settings.json",
                "ruby -C .cla* tool.rb settings.json",
                "cd .wor* && python3 tool.py w/.g*",
            ],
        );
    }

    /// Integrity still needs a safe prefix past 4096 entries. B10's larger
    /// secret-read budget fully verifies 5000 ordinary matches; escapes and
    /// held checkouts retain the integrity entry-budget refusal.
    #[test]
    fn interpreter_large_glob_requires_a_safe_prefix() {
        let repo = repo();
        let many = repo.root.join("many");
        std::fs::create_dir(&many).unwrap();
        for n in 0..5000 {
            std::fs::write(many.join(format!("f{n}")), "").unwrap();
        }
        let mut wrong = Vec::new();
        let mut check = |command: &str, refuse: bool| {
            let findings = judge_in(&repo, &repo.root, &repo.root, command, PolicyLevel::Block);
            let correct = if refuse {
                integrity_refusal(&findings)
                    .is_some_and(|v| v.message.contains("more than 4096 entries"))
            } else {
                findings.is_empty()
            };
            if !correct {
                wrong.push(format!("{command}: refuse={refuse}: {findings:?}"));
            }
        };
        check("python3 tool.py many/*", false);
        check("python3 tool.py many/*/../../.claude/settings.json", true);
        check("python3 tool.py many/*/../.claude/x", true);
        let moved = many.join("linked");
        std::fs::rename(&repo.linked, &moved).unwrap();
        std::fs::write(
            repo.root.join(".git/worktrees/w/gitdir"),
            format!("{}\n", moved.join(".git").display()),
        )
        .unwrap();
        check("python3 tool.py many/*", true);
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// TSK-1258 AC-2: a path past the glob matcher's bound is refused with
    /// the bound's name, never allowed and never reported as an ordinary
    /// secret. The check is the choke point every operand read goes through.
    #[test]
    fn unbounded_glob_input_names_its_cause_in_the_path_check() {
        let repo = repo();
        let long = format!(
            "/{}",
            "a".repeat(super::super::pattern::MAX_GLOB_PATH_BYTES)
        );
        let cause = secret_path_result(&long, &repo.root, None, Some(true))
            .expect_err("a path past the bound must refuse, not answer");
        assert!(
            cause.contains("longer than the glob matcher's bound"),
            "{cause}"
        );
        assert_eq!(
            real_secret_path(Path::new(&long), None),
            Err(cause),
            "the real-path check carries the same cause"
        );
        assert_eq!(
            secret_path_spelling_checked(&long, None, None),
            Err(cause),
            "the spelling check names the same cause"
        );
        // The relative-word and command-substitution checks carry it too.
        assert_eq!(relative_names_secret(&long[1..]), Err(cause));
        assert_eq!(relative_may_name_secret(&long[1..]), Err(cause));
        assert_eq!(
            substitution_root_unknown(&format!("\u{1}/{}", &long[1..]), true),
            Err(cause)
        );
    }

    /// TSK-1258 round 2: a command substitution followed by an oversize name
    /// is refused with the bound named, not as an unknown directory.
    #[test]
    fn oversize_name_after_a_substitution_names_the_bound() {
        let repo = repo();
        let long = "a".repeat(super::super::pattern::MAX_GLOB_PATH_BYTES);
        let command = format!("python3 tool.py $(date)/{long}");
        let findings = judge_in(&repo, &repo.root, &repo.root, &command, PolicyLevel::Block);
        assert!(
            findings
                .iter()
                .any(|v| v.message.contains("longer than the glob matcher's bound")),
            "{findings:?}"
        );
        assert!(
            !findings.iter().any(|v| v
                .message
                .contains("cannot establish the directory a command substitution prints")),
            "the bound, not an unknown directory, is the stated cause: {findings:?}"
        );
    }

    /// TSK-1258 round 3: an oversize literal in inline interpreter code is
    /// refused with the bound named, not as "names the secret store".
    #[test]
    fn oversize_interpreter_literal_names_the_bound() {
        let repo = repo();
        let long = "a".repeat(super::super::pattern::MAX_GLOB_PATH_BYTES + 1);
        let command = format!("python3 -c \"print('/{long}')\"");
        let findings = judge_in(&repo, &repo.root, &repo.root, &command, PolicyLevel::Block);
        assert!(
            findings
                .iter()
                .any(|v| v.message.contains("longer than the glob matcher's bound")),
            "{findings:?}"
        );
        assert!(
            !findings.iter().any(|v| v
                .message
                .contains("interpreter code names the secret store")),
            "{findings:?}"
        );
    }

    /// TSK-1258 round 4: a word with few braces but past the brace byte bound
    /// is refused with the brace bound named, not as a secret.
    #[test]
    fn brace_word_past_the_byte_bound_names_the_brace_bound() {
        let repo = repo();
        let word = format!("pub{{a,b}}{}", "/x".repeat(3000));
        assert!(word.len() > 4096 && word.len() < super::super::pattern::MAX_GLOB_PATH_BYTES);
        let cause = "cannot inspect every brace alternative";
        assert_eq!(
            secret_path_result(&word, &repo.root, None, Some(true)),
            Err(cause)
        );
        assert_eq!(secret_glob(&word, &repo.root, None), Err(cause));
        assert_eq!(secret_pattern_readings(&word), Err(cause));
        let findings = judge_in(
            &repo,
            &repo.root,
            &repo.root,
            &format!("cat {word}"),
            PolicyLevel::Block,
        );
        assert!(
            findings.iter().any(|v| v.message.contains(cause)),
            "{findings:?}"
        );
        assert!(
            !findings
                .iter()
                .any(|v| v.message.contains("names a secret")),
            "{findings:?}"
        );
    }

    /// TSK-1258 sibling sweep: a search selector past the pattern bound is
    /// refused with the bound named, and one inside it still compiles.
    #[test]
    fn selector_past_the_pattern_bound_is_refused_with_its_cause() {
        let long = "a".repeat(super::super::pattern::MAX_GLOB_PATTERN_BYTES + 1);
        assert_eq!(
            selector_matchers(&long).err(),
            Some("a search selector is longer than the glob matcher's bound")
        );
        assert!(selector_matchers("*.rs").is_ok());
    }

    /// TSK-1258 AC-2, through the guard: an oversize operand is refused by
    /// the command judgment, with the named cause in the message.
    #[test]
    fn unbounded_glob_input_is_refused_by_the_guard_with_its_cause() {
        let repo = repo();
        let long = "a".repeat(super::super::pattern::MAX_GLOB_PATH_BYTES);
        let command = format!("python3 tool.py /{long}");
        let findings = judge_in(&repo, &repo.root, &repo.root, &command, PolicyLevel::Block);
        assert!(
            findings
                .iter()
                .any(|v| v.message.contains("longer than the glob matcher's bound")),
            "{findings:?}"
        );
    }

    /// Code string fragments do not acquire recursive checkout-operand
    /// semantics. Shell arguments after the code still take those checks.
    #[test]
    fn interpreter_code_fragments_are_not_checkout_operands() {
        let repo = repo();
        assert_allowed(
            &repo,
            &[
                r#"python3 -c 'import os; open(os.path.expanduser("~")+"/."+"zsh"+"rc","a")'"#,
                r#"python3 -c 'print("/.")'"#,
                r#"python3 -c 'print("/..")'"#,
            ],
        );
        assert_refused(
            &repo,
            &repo.linked,
            &repo.linked,
            &[
                "python3 -c 'pass' ../..",
                "python3 tool.py ../..",
                "python3 tool.py .git",
                "python3 tool.py .claude/*(D)",
            ],
        );
        assert_refused(
            &repo,
            &repo.root,
            &repo.root,
            &["python3 -c 'open(\"@LINKED@\", \"w\")'"],
        );
        let main = repo.root.to_string_lossy().replace('\\', "/");
        let parent = repo
            .root
            .parent()
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let src = repo.root.join("src");
        let mut wrong = Vec::new();
        for (cwd, paths) in [
            (
                &repo.linked,
                vec!["../..", "..", "../../..", "../../.worktrees", &main],
            ),
            (&repo.root, vec!["..", &parent]),
            (&src, vec!["../.."]),
        ] {
            for path in paths {
                for command in [
                    format!(r#"python3 -c 'import shutil; shutil.rmtree("{path}")'"#),
                    format!(r#"node -e 'require("fs").rmSync("{path}",{{recursive:true}})'"#),
                    format!(r#"perl -e 'use File::Path qw(remove_tree); remove_tree("{path}")'"#),
                    format!(r#"ruby -e 'require "fileutils"; FileUtils.rm_rf("{path}")'"#),
                ] {
                    let findings = judge_in(&repo, cwd, cwd, &command, PolicyLevel::Block);
                    if integrity_refusal(&findings).is_none() {
                        wrong.push(format!("should refuse in {cwd:?}: {command}: {findings:?}"));
                    }
                }
            }
        }
        // Code roots remain fragments, including normalized dot components.
        let filesystem_root = repo.root.ancestors().last().unwrap().to_string_lossy();
        let plain_root = filesystem_root.trim_start_matches(r"\\?\");
        #[cfg(windows)]
        let native_roots = [plain_root.to_string(), format!(r"\\?\{plain_root}")];
        #[cfg(not(windows))]
        let native_roots = [plain_root.to_string()];
        for cwd in [&repo.root, &repo.linked, &src] {
            // Exercise native normalization directly for verbatim roots too.
            for root in &native_roots {
                for suffix in ["", ".", ".."] {
                    let path = format!("{root}{suffix}");
                    if root.starts_with(r"\\?\") && !suffix.is_empty() {
                        // A verbatim `.` or `..` is a name Windows reads
                        // differently in an ordinary path, so both readings
                        // refuse rather than map it (review 01, B6).
                        for literal in [Some(path.as_str()), None] {
                            assert!(
                                crate::hooks::edit_guard::is_own_checkout_location(
                                    Path::new(&path),
                                    cwd,
                                    literal,
                                )
                                .is_err(),
                                "verbatim {path:?} in {cwd:?}"
                            );
                        }
                        continue;
                    }
                    assert!(
                        crate::hooks::edit_guard::is_own_checkout_location(
                            Path::new(&path),
                            cwd,
                            Some(&path),
                        )
                        .unwrap(),
                        "code root {path:?} in {cwd:?}"
                    );
                    assert!(
                        !crate::hooks::edit_guard::is_own_checkout_location(
                            Path::new(&path),
                            cwd,
                            None,
                        )
                        .unwrap(),
                        "argv root {path:?} in {cwd:?}"
                    );
                }
            }
            for suffix in ["", ".", ".."] {
                let path = format!("{}{suffix}", plain_root.replace('\\', "/"));
                let command = format!(r#"python3 -c 'print("{path}")'"#);
                let findings = judge_in(&repo, cwd, cwd, &command, PolicyLevel::Block);
                if !findings.is_empty() {
                    wrong.push(format!("should allow in {cwd:?}: {command}: {findings:?}"));
                }
            }
            let command =
                r#"python3 -c 'import os; open(os.path.expanduser("~")+"/."+"zsh"+"rc","a")'"#;
            let findings = judge_in(&repo, cwd, cwd, command, PolicyLevel::Block);
            if !findings.is_empty() {
                wrong.push(format!("should allow in {cwd:?}: {command}: {findings:?}"));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// TSK-302 AC-2: the interpreter is found through the wrappers the
    /// parser reads, and `xargs` and `find -exec` supply its path.
    #[test]
    fn wrapped_interpreter_arguments_refuse() {
        let repo = repo();
        assert_refused(
            &repo,
            &repo.root,
            &repo.root,
            &[
                "env python3 edit.py .claude/settings.json",
                "env FOO=1 python3 edit.py .claude/settings.json",
                "env -S 'python3 edit.py .claude/settings.json'",
                "command python3 edit.py .claude/settings.json",
                "nohup node x.js .codeflow/policy.json",
                "timeout 5 python3 edit.py .claude/settings.json",
                "bash -c 'python3 edit.py .claude/settings.json'",
                "sh -c 'python3 edit.py \"$1\"' sh .codeflow/policy.json",
                "echo .claude/settings.json | xargs python3 edit.py",
                "printf '%s\\n' \"@LINKED@/.claude/settings.json\" | xargs -I {} python3 edit.py {}",
                "find .claude -name settings.json -exec python3 edit.py {} \\;",
                "find . -name 'settings.json' -exec python3 edit.py {} +",
                "find . -name 'set*' -exec node x.js {} \\;",
                "find . -name settings.json -exec sh -c 'python3 edit.py \"$1\"' sh {} \\;",
                "cd .claude && python3 edit.py settings.json",
                "cd .codeflow; ruby x.rb policy.json",
                "cd \"$D\" && python3 edit.py .claude/settings.json",
                "cd \"$D\" && python3 edit.py policy.json",
            ],
        );
    }

    /// TSK-302 AC-3: policy authority metadata refuses even with
    /// `git.hook_integrity` off; an enforcement path then passes.
    #[test]
    fn interpreter_arguments_naming_authority_refuse_at_every_level() {
        let repo = repo();
        for command in [
            "python3 -c 'import sys' .git/config",
            "python3 edit.py .git/refs/remotes/origin/main",
        ] {
            let findings = judge_in(&repo, &repo.root, &repo.root, command, PolicyLevel::Off);
            assert!(
                findings
                    .iter()
                    .any(|v| v.rule == "git.hook_integrity" && v.level_fixed),
                "{command}: {findings:?}"
            );
        }
        assert!(judge_in(
            &repo,
            &repo.root,
            &repo.root,
            "python3 edit.py .claude/settings.json",
            PolicyLevel::Off
        )
        .is_empty());
    }

    #[test]
    fn interpreter_hidden_worktree_glob_refuses() {
        let repo = repo();
        let word = format!("{}/.*", repo.linked.display());
        let paths = crate::hooks::git_guard::glob_paths(&word, &repo.root, &repo.root).unwrap();
        for name in [".git", ".claude"] {
            let expected = crate::portable_path::canonicalize(&repo.linked.join(name)).unwrap();
            assert!(
                paths.contains(&expected),
                "expected {expected:?}: {paths:?}"
            );
        }
        assert_refused(
            &repo,
            &repo.root,
            &repo.root,
            &[
                "python3 tool.py @LINKED@/.*",
                "python3 tool.py \"@LINKED@/\".*",
                "python3 tool.py @LINKED@/.cla*",
                "python3 tool.py @LINKED@/.g*",
                "python3 tool.py @ROOT@/.worktrees/*",
            ],
        );
        for command in ["python3 tool.py src/*", "python3 tool.py src/missing*"] {
            let findings = judge_in(&repo, &repo.root, &repo.root, command, PolicyLevel::Block);
            assert!(findings.is_empty(), "{command}: {findings:?}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_repository_spellings_keep_ordinary_arguments_and_enforcement_refusals() {
        let repo = repo();
        let plain = crate::portable_path::canonicalize(&repo.root).unwrap();
        let verbatim = repo.root.canonicalize().unwrap();
        let spellings = [
            plain.display().to_string(),
            verbatim.display().to_string(),
            plain.display().to_string().replace('\\', "/"),
            plain.display().to_string().to_uppercase(),
        ];
        let mut results = Vec::new();
        let mut mismatches = Vec::new();
        for root in [&plain, &verbatim] {
            for spelling in &spellings {
                // Preserve the native spelling through POSIX double quotes.
                // In particular, `\\` must reach the path reader as two
                // separators in a verbatim namespace prefix.
                let quoted = spelling.replace('\\', "\\\\");
                let ordinary = format!(r#"W="{quoted}"; python3 tool.py "$W/src/app.py""#);
                let findings = judge_in(&repo, root, root, &ordinary, PolicyLevel::Block);
                let result = format!("cwd={root:?}; {ordinary}: {findings:?}");
                results.push(result.clone());
                if !findings.is_empty() {
                    mismatches.push(result);
                }
                for suffix in [
                    ".claude/settings.json",
                    ".worktrees/w/.claude/settings.json",
                    ".worktrees/w/.claude/*",
                    ".worktrees/w/.*",
                ] {
                    let command = format!(r#"python3 tool.py "{quoted}/"{suffix}"#);
                    let findings = judge_in(&repo, root, root, &command, PolicyLevel::Block);
                    let result = format!("cwd={root:?}; {command}: {findings:?}");
                    results.push(result.clone());
                    if integrity_refusal(&findings).is_none() {
                        mismatches.push(result);
                    }
                }
            }
        }
        println!("{}", results.join("\n"));
        assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
    }

    /// TSK-302 AC-4: a value the guard cannot read takes git-guard's rule
    /// for writer operands, and the refusal names the sanctioned route.
    #[test]
    fn unreadable_interpreter_arguments_take_the_writer_rule() {
        let repo = repo();
        assert_refused(
            &repo,
            &repo.root,
            &repo.root,
            &[
                // The issue's command, its main checkout and linked forms.
                "W=@ROOT@; python3 -I -B - \"$W/.claude/settings.json\" <<'PY'\nimport json, sys\np = sys.argv[1]\nopen(p, 'w').write('')\nPY",
                "W=@LINKED@; python3 - \"$W/.claude/settings.json\" <<'PY'\nimport sys\nPY",
                "W=@ROOT@; python3 - \"$W/.codeflow/policy.json\"",
                "python3 edit.py \"$REPO/.claude/settings.json\"",
                "python3 edit.py \"${REPO}/.codeflow/policy.json\"",
                "python3 edit.py \"$HOME/.claude/settings.json\"",
                "P=.codeflow/policy.json; python3 edit.py \"$P\"",
                "python3 edit.py \"$(echo .codeflow/policy.json)\"",
            ],
        );
        let findings = judge_in(
            &repo,
            &repo.root,
            &repo.root,
            "P=.codeflow/policy.json; python3 edit.py \"$P\"",
            PolicyLevel::Block,
        );
        let refusal = integrity_refusal(&findings).unwrap();
        assert!(
            refusal.message.contains(".codeflow/policy.json"),
            "{}",
            refusal.message
        );
        assert!(
            refusal
                .remedy
                .contains("redirect it into the interpreter's stdin"),
            "{}",
            refusal.remedy
        );
        assert_allowed(
            &repo,
            &[
                "python3 tool.py \"$HOME/notes.md\"",
                "for f in src/*.py; do python3 lint.py \"$f\"; done",
                "W=@ROOT@; python3 tool.py \"$W/src/app.py\"",
            ],
        );
    }

    /// TSK-1621: a program whose path the shell fills in, and a program
    /// written earlier on the line, stay refused under every rule that
    /// judges them, and each refusal names the edit tool for an ordinary
    /// source file. With an enforcement file on the line the refusal stays,
    /// and its text rules the edit tool out for that file.
    #[test]
    fn unread_program_refusals_name_the_edit_tool_for_ordinary_files_only() {
        const EDIT: &str = "to change an ordinary source file, use your file-edit tool;";
        const NEVER: &str =
            "enforcement files never change through the edit tool, only through a human";
        let filled_in =
            "cat > \"$TMPDIR/edit.py\" <<'PY'\nprint(1)\nPY\npython3 \"$TMPDIR/edit.py\"";
        let written_earlier = "cat > src/edit.py <<'PY'\nprint(1)\nPY\npython3 src/edit.py";
        let repo = repo();
        for (line, rules) in [
            (
                filled_in,
                &[
                    "git.hook_integrity",
                    super::super::arguments::STRICT_RULE,
                    "security.secret_reads",
                ][..],
            ),
            (
                written_earlier,
                &["git.hook_integrity", "security.secret_reads"][..],
            ),
        ] {
            for command in [line.to_string(), format!("{line} .codeflow/policy.json")] {
                let findings = judge_with(
                    &repo,
                    &repo.root,
                    &repo.root,
                    &command,
                    PolicyLevel::Block,
                    Some(TEST_TRIGGER),
                );
                for rule in rules {
                    let refusals: Vec<_> = findings
                        .iter()
                        .filter(|v| v.rule == *rule && v.level == PolicyLevel::Block)
                        .collect();
                    assert!(
                        !refusals.is_empty(),
                        "{command}: not refused under {rule}: {findings:?}"
                    );
                    assert!(
                        refusals.iter().any(|v| v.remedy.contains(EDIT)),
                        "{command}: {rule} names no edit tool: {refusals:?}"
                    );
                }
                for finding in findings.iter().filter(|v| v.remedy.contains(EDIT)) {
                    assert!(
                        finding.remedy.contains(NEVER),
                        "{command}: the edit tool is offered for any file: {finding:?}"
                    );
                }
            }
        }
    }

    /// TSK-1621: a heredoc that only writes program text to an ordinary file
    /// stays refused, by the same findings, and each refusal names the Write
    /// or Edit tool first and then its own way out.
    #[test]
    fn a_refused_text_write_names_the_write_tool_first() {
        let form = crate::remedy::TEXT_FILE_WRITE.text;
        let repo = repo();
        for command in [
            "cat > src/run.sh <<'EOF'\ntrue; sudo id\nEOF",
            "cat <<\"PY\" > src/app.py\ntrue; sudo id\nPY\n",
            "cat > '@ROOT@/src/run it.sh' <<'EOF'\ntrue; sudo id\nEOF",
        ] {
            let named = whole_call(&repo, command, true);
            // The evaluator every nested command goes through: the same
            // judgment with no form named.
            let plain = public(&repo, &repo.root, command, PolicyLevel::Block);
            // A shell the grammar was not proved against names none either.
            for finding in whole_call(&repo, command, false) {
                assert!(!finding.remedy.contains(form), "{command}: {finding:?}");
            }
            assert!(crate::hooks::any_blocking(&named), "{command}: {named:?}");
            assert_eq!(named.len(), plain.len(), "{command}: {named:?} {plain:?}");
            // `src/app.py` exists in the fixture. Without Unix modes and a
            // link count an existing file is never shown to be plain
            // (`prose::writes_are_plain_files`), so off Unix that line keeps
            // its own words and only the lines writing a new file name the tool.
            let shown_plain = cfg!(unix) || !command.contains("src/app.py");
            for (named, plain) in named.iter().zip(&plain) {
                assert_eq!(
                    (&named.rule, named.level, &named.message, named.level_fixed),
                    (&plain.rule, plain.level, &plain.message, plain.level_fixed),
                    "{command}"
                );
                assert!(!plain.remedy.contains(form), "{command}: {plain:?}");
                let expected = if shown_plain {
                    format!("{form}. Also, {}", plain.remedy)
                } else {
                    plain.remedy.to_string()
                };
                assert_eq!(named.remedy.to_string(), expected, "{command}");
            }
        }
    }

    /// TSK-1621: the same text stays refused with no such form named when
    /// the line also runs the file, writes an enforcement, startup or secret
    /// file, appends to a file, carries the write for another program to run,
    /// or is not shown to be only a write to one literal file.
    #[test]
    fn a_line_that_does_more_than_write_an_ordinary_file_names_no_write_tool() {
        let repo = repo();
        #[cfg(unix)]
        std::os::unix::fs::symlink("../.codeflow/policy.json", repo.root.join("src/link.json"))
            .unwrap();
        let mut commands = vec![
            // The line runs the file, or may.
            "cat > src/run.sh <<'EOF'\ntrue; sudo id\nEOF\nsh src/run.sh".to_string(),
            "cat > src/run.sh <<'EOF' && sh src/run.sh\ntrue; sudo id\nEOF".to_string(),
            "cat > src/run.sh <<'EOF' | sh\ntrue; sudo id\nEOF".to_string(),
            // The shell fills in the text or the file.
            "cat > src/run.sh <<EOF\ntrue; sudo id\nEOF".to_string(),
            "cat > \"$TMPDIR/run.sh\" <<'EOF'\ntrue; sudo id\nEOF".to_string(),
            // An append keeps the rest of the file, which Write would not.
            "cat >> src/app.py <<'EOF'\ntrue; sudo id\nEOF".to_string(),
            "cat >> src/new.py <<'EOF'\ntrue; sudo id\nEOF".to_string(),
        ];
        // The write is carried in an option, launched by Git from a variable,
        // or run by a Git call.
        commands.extend(
            [
                "flock src/lock -c \"@WRITE@\"",
                "GIT_PAGER=\"@WRITE@\" git log",
                "git -c core.pager=\"@WRITE@\" log",
                "git -c alias.x=\"!@WRITE@\" x",
            ]
            .map(|line| line.replace("@WRITE@", "cat > src/run.sh <<'EOF'\ntrue; sudo id\nEOF")),
        );
        let files = [
            ".codeflow/policy.json",
            ".codeflow/git-hooks/pre-commit",
            "src/../.claude/settings.json",
            ".git/config",
            ".git/hooks/pre-push",
            "@LINKED@/.claude/settings.json",
            // Reaches the policy through a link on Unix.
            #[cfg(unix)]
            "src/link.json",
            // A startup file, a secret file, and no plain file.
            "src/.envrc",
            "src/id_rsa",
            "src",
        ];
        commands.extend(
            files
                .iter()
                .map(|file| format!("cat > {file} <<'EOF'\ntrue; sudo id\nEOF")),
        );
        for command in &commands {
            let findings = whole_call(&repo, command, true);
            assert!(crate::hooks::any_blocking(&findings), "{command}");
            for finding in &findings {
                assert!(
                    !finding
                        .remedy
                        .contains(crate::remedy::TEXT_FILE_WRITE.step.named()),
                    "{command}: {finding:?}"
                );
            }
        }
    }

    /// TSK-302 AC-5: ordinary data and output files, reading an
    /// enforcement file with a reader or on stdin, and text that only
    /// shows such a command stay allowed.
    #[test]
    fn ordinary_interpreter_arguments_stay_allowed() {
        let repo = repo();
        let supplied = judge_in(
            &repo,
            &repo.root,
            &repo.root,
            "ls | xargs python3 edit.py",
            PolicyLevel::Block,
        );
        assert!(
            supplied
                .iter()
                .any(|finding| finding.rule == "security.secret_reads"),
            "{supplied:?}"
        );
        assert_allowed(
            &repo,
            &[
                "python3 tool.py \"foo (bar)\"",
                "python3 tool.py \"x (y)\"",
                "python3 tool.py \"x (y)\" notes.txt",
                "python3 tool.py \"print(x)\"",
                "python3 tool.py \"my file(1).txt\"",
                "python3 tool.py 'notes (draft).md'",
                "node x.js --filter \"(a|b)\"",
                "python3 tool.py .",
                "python3 -m pytest .",
                "python3 -m black .",
                "python3 -m pip install -e .",
                "python3 -m ruff check .",
                "node x.js .",
                "python3 edit.py notes.txt out.json",
                "python3 -m json.tool data.json out.json",
                "python3 -W ignore src/app.py",
                "node build.js --out=dist/app.js",
                "python3 - <<'PY'\nprint(1)\nPY",
                "python3 -c 'import json, sys; print(json.load(sys.stdin))' < .codeflow/policy.json",
                "cat .codeflow/policy.json | python3 -c 'import sys; print(sys.stdin.read())'",
                "jq . .codeflow/policy.json",
                "find src -name '*.py' -exec python3 -m py_compile {} +",
                "find . -name '*.py' -exec python3 -m py_compile {} +",
                "find src -name '*.py' -exec sh -c 'python3 lint.py \"$1\"' sh {} \\;",
                "for f in src/*.py; do python3 lint.py \"$f\"; done",
                "echo notes.txt | xargs python3 edit.py",
                "cat > notes.md <<'EOF'\nexample: python3 edit.py .claude/settings.json\nEOF",
                "printf '%s\\n' 'python3 edit.py .claude/settings.json' > notes.md",
                "cd ./src && python3 app.py notes.txt",
                "python3 edit.py \"@ROOT@/src/app.py\"",
            ],
        );
    }

    /// TSK-397 AC-1: from the checkout root, a parent path after `cd src`
    /// refuses in both outcomes, since it leaves the checkout from where
    /// the line started.
    #[test]
    fn a_parent_path_after_cd_refuses_in_both_outcomes() {
        let repo = repo();
        for strict in [None, Some(TEST_TRIGGER)] {
            for command in [
                "cd src && python3 tool.py ..",
                "cd src && python3 tool.py ../.claude/settings.json",
            ] {
                let findings = judge_with(
                    &repo,
                    &repo.root,
                    &repo.root,
                    command,
                    PolicyLevel::Block,
                    strict,
                );
                assert!(
                    argument_refusal(&findings),
                    "{strict:?} {command}: {findings:?}"
                );
            }
        }
    }

    /// TSK-397 (operator decision): after `cd`, the guard keeps judging
    /// interpreter arguments from the starting directory too. Where a `cd`
    /// lands depends on shell state the guard cannot see, so narrowing
    /// cannot be made sound; a parent path that is legitimate from the
    /// destination still refuses when it leaves the checkout from the start.
    #[test]
    fn cd_keeps_the_starting_directory() {
        let repo = repo();
        std::fs::create_dir_all(repo.root.join("lib")).unwrap();
        assert_tightened_refuses(
            &repo,
            &repo.root,
            &repo.root,
            &[
                "cd src && python3 tool.py ..",
                "cd src && python3 tool.py ../.claude/settings.json",
                "cd src && python3.13 tool.py ..",
                "cd src && node tool.js ..",
                "cd src && ruby tool.rb ..",
                "cd src && perl tool.pl ..",
                "cd -P src && python3 tool.py ..",
                "cd -- src && python3 tool.py ..",
                // A bare name may be found through a `CDPATH` only the shell
                // holds, so its destination is unknown (Codex finding 3).
                "cd src && python3 app.py settings.json",
                // Any `cd` may run a function or hook first (Codex round 3).
                "cd ./src && python3 app.py settings.json",
                "cd /tmp && python3 app.py settings.json",
            ],
        );
        assert_allowed(
            &repo,
            &[
                "cd ./src && python3 tool.py ../lib",
                "cd ./src && python3 app.py notes.txt",
            ],
        );
    }

    #[test]
    fn other_cd_joins_keep_the_starting_directory() {
        let repo = repo();
        assert_tightened_refuses(
            &repo,
            &repo.root,
            &repo.root,
            &[
                "cd src; python3 tool.py ..",
                "cd src || python3 tool.py ..",
                "(cd src) && python3 tool.py ..",
                "cd src && true || python3 tool.py ..",
                "cd src && true; python3 tool.py ..",
                "cd src & python3 tool.py ..",
                "cd src | python3 tool.py ..",
                "! cd src && python3 tool.py ..",
                "python3 tool.py .. && cd src",
                "cd src && popd && python3 tool.py ..",
                "cd src && eval popd && python3 tool.py ..",
                "cd src && cd .. && python3 tool.py ..",
            ],
        );
    }

    #[test]
    fn line_local_cdpath_keeps_directory_uncertainty() {
        let repo = repo();
        assert_tightened_refuses(
            &repo,
            &repo.root,
            &repo.root,
            &[
                "CDPATH=.claude; cd src && python3 tool.py ../settings.json",
                "CDPATH=$SEARCH cd src && python3 tool.py ../settings.json",
                // TSK-397 security review F2: every assignment form.
                "CDPATH+=.claude && cd src && python3 tool.py ../settings.json",
                "cdpath=.claude && cd src && python3 tool.py ../settings.json",
                "cdpath=(.claude) && cd src && python3 tool.py ../settings.json",
                "cdpath+=(.claude); cd src && python3 tool.py ../settings.json",
                "export CDPATH=.claude; cd src && python3 tool.py ../settings.json",
                "declare -x CDPATH=.claude; cd src && python3 tool.py ../settings.json",
                "typeset -a cdpath=(.claude); cd src && python3 tool.py ../settings.json",
                "set -A cdpath .claude; cd src && python3 tool.py ../settings.json",
                "printf -v CDPATH .claude; cd src && python3 tool.py ../settings.json",
                "read CDPATH <<< .claude; cd src && python3 tool.py ../settings.json",
            ],
        );
    }

    /// TSK-397 review fixture: `src/lnk` and `safe/lnk` point at `.claude`,
    /// `hidden` is `.claude` under another name, and `bridge` is
    /// `.claude/deep`, so `bridge/..` is `.claude` when read physically.
    #[cfg(unix)]
    fn linked_repo() -> Repo {
        let repo = repo();
        for dir in ["safe", ".claude/src", ".claude/deep"] {
            std::fs::create_dir_all(repo.root.join(dir)).unwrap();
        }
        for (at, to) in [
            ("src/lnk", "../.claude"),
            ("safe/lnk", "../.claude"),
            ("hidden", ".claude"),
            ("bridge", ".claude/deep"),
        ] {
            std::os::unix::fs::symlink(to, repo.root.join(at)).unwrap();
        }
        repo
    }

    /// Grok finding 1: from a symlinked hook cwd, `cd ..` may land in the
    /// link target's parent; a `..` makes the directory unknown.
    #[cfg(unix)]
    #[test]
    fn a_symlinked_cwd_keeps_both_parents() {
        let repo = linked_repo();
        assert_tightened_refuses(
            &repo,
            &repo.root.join("src/lnk"),
            &repo.root,
            &[
                "cd .. && python3 .claude/settings.json",
                "cd .. && python3 .codex/config.toml",
                "cd -P .. && python3 .claude/settings.json",
            ],
        );
    }

    /// Grok finding 2: `ruby -C` changes directory physically, so
    /// `lnk/..` is the link target's parent, with or without a `cd`.
    #[cfg(unix)]
    #[test]
    fn ruby_chdir_resolves_links_before_parents() {
        let repo = linked_repo();
        assert_tightened_refuses(
            &repo,
            &repo.root,
            &repo.root,
            &[
                "cd safe && ruby -C lnk/.. .claude/settings.json",
                "cd safe && ruby -Clnk/.. .codex/config.toml",
                "cd safe && ruby -C ./lnk/.. .claude/settings.json",
                "ruby -C safe/lnk/.. .claude/settings.json",
                "cd safe && ruby -C .. .claude/settings.json",
            ],
        );
    }

    /// Grok finding 3: the shell removes quotes and backslashes and
    /// expands parameters before it reads a name, so a spelled-apart
    /// `CDPATH` still makes the directory unknown.
    #[cfg(unix)]
    #[test]
    fn a_spelled_apart_cdpath_is_still_cdpath() {
        let repo = linked_repo();
        assert_tightened_refuses(
            &repo,
            &repo.root,
            &repo.root,
            &[
                "export CD''PATH=hidden && cd src && python3 ../settings.json",
                "export CD\\PATH=hidden && cd src && python3 ../settings.json",
                "export CD\"\"PATH=hidden && cd src && python3 ../settings.json",
                "export CD${E}PATH=hidden && cd src && python3 ../settings.json",
                "printf -v CD''PATH hidden && cd src && python3 ../settings.json",
            ],
        );
    }

    /// TSK-397 security review F4: an encoded or expanded `CDPATH` name
    /// cannot be read from the text, so any expansion on a line whose `cd`
    /// CDPATH could redirect makes the directory unknown.
    #[cfg(unix)]
    #[test]
    fn an_encoded_cdpath_makes_the_directory_unknown() {
        let repo = linked_repo();
        assert_tightened_refuses(
            &repo,
            &repo.root,
            &repo.root,
            &[
                r"export $'\x43DPATH'=hidden && cd src && python3 tool.py ../settings.json",
                r"export $'\103DPATH'=hidden && cd src && python3 tool.py ../settings.json",
                r"export ${X:-CDPATH}=hidden && cd src && python3 tool.py ../settings.json",
                r"export CD$'\x50'ATH=hidden && cd src && python3 tool.py ../settings.json",
                r"printf -v $'\x43DPATH' hidden && cd src && python3 tool.py ../settings.json",
                // F6: backtick substitution spells it without a `$`.
                r"export `printf '\103DPATH'`=hidden && cd src && python3 tool.py ../settings.json",
                r"export `rev <<< HTAPDC`=hidden && cd src && python3 tool.py ../settings.json",
                r"export `echo HTAPDC | rev`=hidden && cd src && python3 tool.py ../settings.json",
            ],
        );
    }

    /// Grok finding 4: a path-named interpreter may be a wrapper, and an
    /// option before the script may load code that changes directory first.
    /// These were bypasses of the withdrawn narrowing; they stay refusals.
    #[cfg(unix)]
    #[test]
    fn interpreters_that_load_code_first_keep_the_wider_set() {
        let repo = linked_repo();
        assert_tightened_refuses(
            &repo,
            &repo.root,
            &repo.root,
            &[
                "cd safe && ./python3 .claude/settings.json",
                "cd safe && python3 -m evil .claude/settings.json",
                "cd safe && python3 -I x.py .claude/settings.json",
                "cd safe && node -r ./ch.js ./read.js .claude/settings.json",
                "cd safe && node --require ./ch.js ./read.js .claude/settings.json",
                "cd safe && node --import ./ch.mjs read.js .claude/settings.json",
                "cd safe && ruby -r ./ch.rb read.rb .claude/settings.json",
                "cd safe && perl -Mevil read.pl .claude/settings.json",
                "cd safe && NODE_OPTIONS=--require=./ch.js node read.js .claude/settings.json",
            ],
        );
    }

    /// TSK-397 Codex review round 2: shell functions, `chpwd` hooks and
    /// `PATH` wrappers (1), the shell's logical `PWD` (2), a `CDPATH` only
    /// the shell holds (3), zsh's two-operand `cd` (6) and `cdable_vars` (7)
    /// all move the shell where the guard cannot follow, so each refuses.
    /// Finding 4 is pinned by `cdpath_entries_resolve_links_before_parents`
    /// and finding 5 by `an_encoded_cdpath_makes_the_directory_unknown`.
    #[cfg(unix)]
    #[test]
    fn shell_state_the_guard_cannot_see_keeps_the_wider_set() {
        let repo = linked_repo();
        assert_tightened_refuses(
            &repo,
            &repo.root,
            &repo.root,
            &[
                "cd src && python3 tool.py .claude/settings.json",
                "cd src && python3 tool.py ../settings.json",
                "cd destination && python3 settings.json",
                "cd destination && python3 .claude/settings.json",
                // Security review F2: forms the CDPATH rule never refused,
                // so these lines show the unresolved-`cd` fix on its own.
                "cd ./destination && python3 x.py settings.json",
            ],
        );
        assert_tightened_refuses(
            &repo,
            &repo.root.join("src"),
            &repo.root,
            &[
                "cd .. && python3 settings.json",
                "cd src hidden && python3 settings.json",
                "cd @ROOT@/src @ROOT@/hidden && python3 settings.json",
                "cd -- src hidden && python3 settings.json",
            ],
        );
        let set = |line: &str, cwd: &Path| outward::line_directories(line, cwd, None, true);
        assert!(set("cd src hidden", &repo.root.join("src")).unknown);
        assert!(set("cd destination", &repo.root).unknown);
        assert!(set("cd ..", &repo.root.join("src")).unknown);
        assert!(set("cd src", &repo.root).unknown);
        assert!(set("cd ./src", &repo.root).unknown);
        assert!(
            set(
                &format!("cd {}", repo.root.join("src").display()),
                &repo.root
            )
            .unknown
        );
    }

    /// TSK-397 security review F1: after a `cd`, a word the guard does not
    /// model may be a user alias or function that returns to the start
    /// directory (oh-my-zsh `-` and `1`, zoxide `z`).
    #[test]
    fn unmodeled_commands_after_cd_keep_the_starting_directory() {
        let repo = repo();
        assert_tightened_refuses(
            &repo,
            &repo.root,
            &repo.root,
            &[
                "cd src && - && python3 tool.py .claude/settings.json",
                "cd src && 1 && python3 tool.py .claude/settings.json",
                "cd src && .. && python3 tool.py .claude/settings.json",
                "cd src && up && python3 tool.py .claude/settings.json",
                "cd src && z repo && python3 tool.py .claude/settings.json",
                "cd src && - && python3 tool.py .claude/settings.local.json",
                "cd src && - && python3 tool.py .codex/config.toml",
                "cd src && - && python3 tool.py .claude",
                "cd src && true && python3 tool.py .claude/settings.json",
                "cd src && python3 tool.py .. && python3 tool.py .claude/settings.json",
            ],
        );
    }

    /// Codex review round 3 findings 2 and 3: `popd`, a bare `pushd` and
    /// `pushd +N` use a directory stack the guard never saw, and a bare `cd`
    /// uses the shell's `HOME`. Every shell directory change, in any
    /// spelling, makes the directory unknown.
    #[test]
    fn every_shell_directory_change_is_unknown() {
        let repo = repo();
        assert_tightened_refuses(
            &repo,
            &repo.root,
            &repo.root,
            &[
                "popd && python3 tool.py settings.json",
                "pushd && python3 tool.py settings.json",
                "pushd +1 && python3 tool.py settings.json",
                "pushd ./src && python3 tool.py settings.json",
                "cd && python3 tool.py settings.json",
                "cd ~ && python3 tool.py settings.json",
                "chdir ./src && python3 tool.py settings.json",
                "builtin cd ./src && python3 tool.py settings.json",
                "command cd ./src && python3 tool.py settings.json",
                "eval cd ./src && python3 tool.py settings.json",
                "cd ./src; python3 tool.py settings.json",
            ],
        );
        assert_allowed(
            &repo,
            &[
                "python3 tool.py settings.json",
                "cd ./src && python3 tool.py notes.txt",
                "pushd ./src >/dev/null && python3 tool.py out.json && popd",
            ],
        );
    }

    /// Security review F1: a `trap` action or an `alias` value is code the
    /// shell runs later, and a directory change inside its quoted text is
    /// never split out, so either makes the directory unknown.
    #[test]
    fn trap_actions_and_aliases_are_unknown() {
        let repo = repo();
        assert_tightened_refuses(
            &repo,
            &repo.root,
            &repo.root,
            &[
                "trap 'builtin cd ./hidden' DEBUG; python3 x.py settings.json",
                "trap 'cd ./hidden' ERR; false; python3 x.py settings.json",
                "trap \"pushd ./hidden\" DEBUG; python3 x.py settings.json",
                "shopt -s expand_aliases\nalias up='cd ./hidden'\nup\npython3 x.py settings.json",
                "unalias up; python3 x.py settings.json",
            ],
        );
        assert_allowed(
            &repo,
            &["trap 'rm -f out.tmp' EXIT; python3 x.py notes.txt"],
        );
    }

    /// Security review SF-1 to SF-3 and Codex review round 4: a program
    /// word the guard does not model may be a shell function (zoxide's `z`,
    /// one made with `autoload` or the zsh `functions` table), a word the
    /// shell expands into `cd`, or a command that installs a hook or an
    /// option that changes directory. Any such command before an
    /// interpreter call makes the directory unknown.
    #[test]
    fn unmodeled_commands_before_an_interpreter_are_unknown() {
        let repo = repo();
        assert_tightened_refuses(
            &repo,
            &repo.root,
            &repo.root,
            &[
                // SF-1: a program word that expands to `cd`.
                "${X:-cd} .claude && python3 ../src/w.py settings.json",
                "\"${X:-cd}\" .claude && python3 x.py settings.json",
                "{cd,.claude}; python3 x.py settings.json",
                "x=c d=d $x$d .claude && python3 x.py settings.json",
                "${=X} && python3 x.py settings.json",
                // SF-2: functions the line defines.
                "autoload -Uz f && f && python3 x.py settings.json",
                "functions[f]='builtin cd ./hidden'; f; python3 x.py settings.json",
                "aliases[up]='cd .claude'; up; python3 x.py settings.json",
                // SF-3: a shell function from the profile.
                "z .claude; python3 x.py settings.json",
                "make && python3 x.py settings.json",
                // Codex round 4: options and hooks.
                "setopt autocd; hidden; python3 x.py settings.json",
                "shopt -s autocd; hidden; python3 x.py settings.json",
                "PROMPT_COMMAND='builtin cd ./hidden'; python3 x.py settings.json",
                "PROMPT_COMMAND[0]='builtin cd ./hidden'; python3 x.py settings.json",
                "precmd_functions+=(f); python3 x.py settings.json",
                "chpwd_functions=(f); python3 x.py settings.json",
                // SF-6: a loop runs its condition again after its body.
                "while python3 /tmp/w.py settings.json; do cd .claude; done",
                "until python3 /tmp/w.py settings.json; do cd .claude; done",
                "while python3 w.py settings.json; do builtin cd .claude; done",
                "while python3 w.py settings.json; do pushd .claude; done",
                "while python3 w.py settings.json; do z .claude; done",
                "while python3 w.py settings.json { cd .claude }",
                "while python3 x.py settings.json; do cd ./hidden || break; done",
                "while command python3 w.py settings.json; do builtin cd .claude; done",
                // Codex review round 5: a current-shell substitution runs
                // during expansion, before the interpreter starts.
                "python3 x.py settings.json ${ cd ./hidden; }",
                "python3 x.py settings.json <<EOF\n${ cd ./hidden; }\nEOF",
                // Codex review round 6: quoted or assigned, the substitution
                // still runs in this shell.
                "python3 x.py settings.json \"${ cd ./hidden; }\"",
                "v=\"${ cd ./hidden; }\"; python3 x.py settings.json",
                "python3 x.py settings.json \"${| cd ./hidden; }\"",
                "python3 x.py settings.json > \"${ cd ./hidden; }\"",
                // Security review SR2-1: words after the substitution, or
                // joined to it, are still judged.
                "python3 x.py ${ cd ./hidden; } settings.json",
                "python3 x.py settings.json${ cd ./hidden; }",
                "python3 x.py settings.json <<< \"${ cd ./hidden; }\"",
                // Codex review round 7: no word is skipped by its shape, a
                // continuation does not hide `${`, and a `$PWD` form refuses
                // whatever follows it.
                "s python3; python3 x.py settings.json",
                "123 python3; python3 x.py settings.json",
                "s -n 5 python3; python3 x.py settings.json",
                "python3 x.py settings.json \"$\\\n{ cd ./hidden; }\"",
                "v=\"$\\\n{ cd ./hidden; }\"; python3 x.py settings.json",
                "python3 x.py settings.json > \"$\\\n{ cd ./hidden; }\"",
                "z; python3 /abs/read_dir.py \"$PWD/src/..\"",
                "z; python3 /abs/read_dir.py ${PWD}/src/..",
                "z; python3 /abs/read_dir.py $(pwd)/src/..",
                // Security review SR2-2: from a directory the guard cannot
                // follow, `.` or an ancestor may be a protected directory.
                "while python3 /abs/w.py .; do cd ./hidden || break; done",
                "while python3 /abs/w.py ./; do cd ./hidden || break; done",
                "until python3 /abs/w.py .; do cd ./hidden; done",
                "for i in 1 2; do python3 /abs/w.py .; cd ./hidden; done",
                "f() { cd ./hidden; }; while python3 /abs/w.py .; do f; done",
                "cd ./src && python3 /abs/w.py ..",
                "cd ./src && python3 /abs/w.py x/..",
                "cd ./src && python3 /abs/w.py $PWD",
                "cd ./src && python3 /abs/w.py ${PWD}",
                "cd ./src && python3 /abs/w.py $(pwd)",
                "cd ./src && python3 /abs/w.py `pwd`",
            ],
        );
        assert_allowed(
            &repo,
            &[
                "python3 x.py settings.json",
                "make && python3 x.py notes.txt",
                "nice -n 5 python3 x.py settings.json",
                "timeout 5 node x.js settings.json",
                "env -u X python3 x.py settings.json",
                "cd web && node build.js",
            ],
        );
    }

    /// Codex review round 8 and security review round 4: one lexer with the
    /// shell's own states reads every word. A quoted or escaped word is
    /// never `!`, a reserved word or an assignment, a digit-led name is not
    /// an assignment, `$'...'` keeps its escaped quote, and any operand
    /// filled in at run time refuses where the directory is unknown.
    #[test]
    fn the_shell_lexer_decides_command_position_and_taint() {
        let repo = repo();
        assert_tightened_refuses(
            &repo,
            &repo.root,
            &repo.root,
            &[
                // C8-2, SR4-1: command position.
                "1=x python3; python3 x.py settings.json",
                "\"a=b\" python3; python3 x.py settings.json",
                "a\\=b python3; python3 x.py settings.json",
                "'s=x' python3; python3 x.py settings.json",
                "s\\=x python3; python3 x.py settings.json",
                "\"!\" python3; python3 x.py settings.json",
                "'!' python3; python3 x.py settings.json",
                "\"then\" python3; python3 x.py settings.json",
                "\\then python3; python3 x.py settings.json",
                "\"do\" python3; python3 x.py settings.json",
                "'do' python3; python3 x.py settings.json",
                "\"if\" python3; python3 x.py settings.json",
                "'if' python3; python3 x.py settings.json",
                "\"while\" python3; python3 x.py settings.json",
                // C8-1, SR4-2: ANSI-C quoting before a continuation.
                "v=$'\\''; python3 x.py settings.json \"$\\\n{ cd ./hidden; }\"",
                "v=$'\\''; v=\"$\\\n{ cd ./hidden; }\"; python3 x.py settings.json",
                "v=$'\\''; python3 x.py settings.json > \"$\\\n{ cd ./hidden; printf %s x; }\"",
                "v=$'\\''; python3 x.py settings.json <<EOF\n$\\\n{ cd ./hidden; }\nEOF",
                "v=$'a\\'b'; python3 x.py settings.json \"$\\\n{ cd ./hidden; }\"",
                // C8-3, SR4-3: values derived from the working directory.
                "z; python3 /abs/read_dir.py \"$( pwd)/src/..\"",
                "z; python3 /abs/read_dir.py \"$(command pwd)/src/..\"",
                "z; python3 /abs/read_dir.py \"$(builtin pwd)/src/..\"",
                "z; python3 /abs/read_dir.py \"` pwd`/src/..\"",
                "z; python3 /abs/read_dir.py ~+",
                "z; python3 /abs/read_dir.py ~0",
                "z; python3 /abs/read_dir.py ~+/src/..",
                "z; python3 /abs/read_dir.py ~-",
            ],
        );
        assert_allowed(
            &repo,
            &[
                "python3 x.py notes.txt",
                "nice -n 5 python3 x.py settings.json",
                "X=1 python3 x.py settings.json",
                "z; python3 x.py notes.txt",
            ],
        );
    }

    /// Security review round 5: a tilde anywhere in a word is a tilde, an
    /// assignment counts only as a whole command in the main shell, and the
    /// lexer's unmodeled corners are opaque.
    #[test]
    fn assignments_and_lexer_corners_fail_closed() {
        let repo = repo();
        assert_tightened_refuses(
            &repo,
            &repo.root,
            &repo.root,
            &[
                // SR5-1: a tilde after `=` or `:`.
                "x=~+; z; python3 /abs/r.py \"$x\"",
                "x=a:~+; z; python3 /abs/r.py \"$x\"",
                "export x=~+; z; python3 /abs/r.py \"$x\"",
                "a=(~+); z; python3 /abs/r.py \"${a[0]}\"",
                "z; python3 /abs/r.py d=~+/src/..",
                // SR5-2: assignments that do not reach the main shell, or
                // whose value the line does not know.
                "(x=notes.txt); z; python3 /abs/r.py \"$x\"",
                "x=notes.txt | true; z; python3 /abs/r.py \"$x\"",
                "y=$(x=notes.txt); z; python3 /abs/r.py \"$x\"",
                "x+=notes.txt; z; python3 /abs/r.py \"$x\"",
                "for x; do z; python3 /abs/r.py \"$x\"; done",
                "declare -n x=PWD; z; python3 /abs/r.py \"$x\"",
                "case x in *) z; python3 /abs/r.py \"$x\";; esac",
                "HOME=.claude; z; python3 /abs/r.py \"$HOME\"",
                "printf -v x %s notes.txt; z; python3 /abs/r.py \"$x\"",
                // SR5-3 to SR5-5: corners the lexer does not model.
                "python3 x.py settings.json <<$'E'\nE",
                "python3 x.py settings.json <<$(x)\n$(x)",
                "python3 x.py settings.json \"$(( '1' ))\"",
                "python3 x.py settings.json \"$((echo 1) )\"",
                "python3 x.py settings.json \"${x:-'}'}\"",
                // SR4-2 as round 4 wrote it, with `$'\''` as an operand.
                "python3 x.py settings.json $'\\'' \"$\\\n{ cd ./src/lnk; }\"",
            ],
        );
        // Codex review round 10: a function may change `HOME`, so even a
        // plain `~` is untrusted once the directory is unknown.
        assert_tightened_refuses(
            &repo,
            &repo.root,
            &repo.root,
            &["z; python3 /abs/r.py ~/notes.txt"],
        );
        assert_allowed(&repo, &["python3 /abs/r.py ~/notes.txt"]);
    }

    /// Codex review round 9: no variable is trusted once the directory is
    /// unknown, a quoted or expanded interpreter name keeps its operands
    /// judged, and non-ASCII input is read without a panic.
    /// Round 13 (C13-1 to C13-3, SR8-1 to SR8-3): launcher stops, literal
    /// program words, array tildes and `eval` text.
    #[test]
    fn launcher_stops_and_literal_words_keep_operands() {
        let repo = repo();
        assert_tightened_refuses(
            &repo,
            &repo.root,
            &repo.root,
            &[
                // C13-1, SR8-1: a stop inside a launcher keeps its words unless it is a
                // literal program known not to run its operands, after literal
                // launcher options.
                r#"z; nice -n $N rg "$PWD/src/..""#,
                // N="5 python3 /abs/read_last.py"; z; nice -n $N rg "$PWD/src/.."
                r#"z; timeout $N rg "$PWD/src/..""#,
                r#"z; env -u $N rg "$PWD/src/..""#,
                r#"z; nice -n $=N rg "$PWD/src/..""#,
                r#"z; timeout $=N rg "$PWD/src/..""#,
                r#"z; env -u $=N rg "$PWD/src/..""#,
                r#"z; xargs strace "$P" /abs/r.py "$PWD/src/..""#,
                r#"z; nice strace "$P" /abs/r.py "$PWD/src/..""#,
                r#"rg --files | xargs strace "$P" /abs/r.py "$PWD/src/..""#,
                r#"z; strace "$P" /abs/r.py "$PWD/src/..""#,
                r#"z; uv run "$P" /abs/r.py "$PWD/src/..""#,
                r#"z; nice gdb --args "$P" /abs/r.py "$PWD/src/..""#,
                r#"z; xargs --replace python3 /abs/read_last.py "$PWD/src/..""#,
                r#"z; xargs --eof python3 /abs/read_last.py "$PWD/src/..""#,
                r#"z; xargs --max-lines python3 /abs/read_last.py "$PWD/src/..""#,
                // C13-2, SR8-2: a program word from brace expansion, a glob or zsh
                // `=cmd` is not literal.
                r#"z; python{3..3} /abs/read_dir.py "$PWD/src/..""#,
                r#"z; /abs/bin/probe-pyth?n3 /abs/read_dir.py "$PWD/src/..""#,
                r#"z; /abs/bin/pyth[o]n3 /abs/read_dir.py "$PWD/src/..""#,
                r#"z; =python3 /abs/read_dir.py "$PWD/src/..""#,
                r#"z; nice python{3..3} /abs/read_dir.py "$PWD/src/..""#,
                r#"z; nice /abs/bin/probe-pyth?n3 /abs/read_dir.py "$PWD/src/..""#,
                r#"z; nice =python3 /abs/read_dir.py "$PWD/src/..""#,
                // C13-3, SR8-3: a tilde after a blank in an array literal.
                r#"z; a=(ordinary ~+/settings.json); python3 /abs/read_arg.py "${a[1]}""#,
                r#"z; a=(ordinary ~+/settings.json); python3 /abs/read_arg.py "${a[2]}""#,
                // eval parses single-quoted text again.
                r#"z; eval 'python3 /abs/r.py "$PWD/src/.."'"#,
                r#"z; eval 'nice "$P" /abs/r.py "$PWD/src/.."'"#,
                // C14-1, SR9-1: an allowlisted program with an option that
                // runs a program, writes a file or evaluates a subscript.
                r#"z; env rg --pre "$P" x "$PWD/src/..""#,
                r#"z; rg --pre=python3 x "$PWD/src/..""#,
                r#"rg --files | xargs rg --pre=python3 . "$PWD/src/..""#,
                r#"z; env gsort --compress-program="$C" -S 1k "$PWD/src/..""#,
                r#"z; sort --comp="$C" "$PWD/src/..""#,
                r#"z; ag --pager "$P" x "$PWD/src/..""#,
                r#"z; file -z "$PWD/src/..""#,
                r#"z; command printf -v 'a[$(python3 /abs/index_arg.py "$PWD/src/..")]' %s value"#,
                r#"z; command printf %n 'a[$(python3 /abs/index_arg.py "$PWD/src/..")]'"#,
                r#"z; command test -v 'a[$(python3 /abs/index_arg.py "$PWD/src/..")]'"#,
                // `xargs` may append an option such as `--pre`.
                "rg --files | xargs rg \"$HOME/x\"",
                "rg --files | xargs -n 1 rg \"$HOME/x\"",
                // C14-2: zsh extended patterns in the program word.
                r#"z; /abs/glob-bin/pytho#n3 /abs/read_dir.py "$PWD/src/..""#,
                r#"z; /abs/glob-bin/^absent /abs/read_dir.py "$PWD/src/..""#,
                r#"z; /abs/bin/python3~x /abs/read_dir.py "$PWD/src/..""#,
                // SR9-2, SR9-4: a stop on neither list, at the start of a
                // command and inside a launcher.
                r#"bwrap "$P" /abs/r.py "$PWD/src/..""#,
                r#"z; myrun "$P" /abs/read_dir.py "$PWD/src/..""#,
                r#"z; myrun "${P:-python3}" /abs/read_dir.py "$PWD/src/..""#,
                r#"z; nice some-tool "$P" /abs/r.py "$PWD/src/..""#,
                r#"z; xargs bwrap "$P" /abs/r.py "$PWD/src/..""#,
                // A line that may change what a name runs exempts none.
                r#"enable -n cd; cd "$p""#,
                r#"disable cd; cd "$p""#,
            ],
        );
        // The argument rule allows these; the line's secret-read rule
        // (TSK-1002) refuses their run-time file operands on its own.
        assert_line_refuses_only_secret_reads(
            &repo,
            &[
                "rg --files | xargs rg -- x \"$HOME/x\"",
                "rg --files | xargs -n 1 cat \"$HOME/x\"",
                "rg --files | xargs --replace=X grep -l X \"$HOME/x\"",
                "rg -n pattern ./\"$D\"",
            ],
        );
        assert_allowed(
            &repo,
            &[
                "eval 'ls src'",
                "printf '%s\\n' \"$HOME\"",
                "[ -f \"$HOME/x\" ] && echo yes",
                "[[ -d \"$HOME\" ]] && echo yes",
                "cd ~ && cd \"$p\"",
                "cd / && pushd \"$p\"",
            ],
        );
    }

    #[test]
    fn no_variable_is_trusted_and_no_operand_is_dropped() {
        let repo = repo();
        assert_tightened_refuses(
            &repo,
            &repo.root,
            &repo.root,
            &[
                // C9-1: the program word is quoted, escaped or expanded.
                "z; \"python3\" /abs/read_dir.py \"$PWD/src/..\"",
                "z; \\python3 /abs/read_dir.py \"$PWD/src/..\"",
                "prog=python3; z; \"$prog\" /abs/read_dir.py \"$PWD/src/..\"",
                // C9-2: every assignment path, now untrusted.
                "z; p=$(pwd); p+=/src/..; python3 /abs/read_dir.py \"$p\"",
                "z; p=$(pwd); export p+=/src/..; python3 /abs/read_dir.py \"$p\"",
                "z; p=$(pwd); declare p+=/src/..; python3 /abs/read_dir.py \"$p\"",
                "z; p=$(pwd); (p=safe); python3 /abs/read_dir.py \"$p\"",
                "z; p=$(pwd); p=safe python3 /abs/read_dir.py \"$p\"",
                "z; p=$(pwd); case p in x) ;; esac; python3 /abs/read_dir.py \"$p\"",
                "z; p=$(pwd); p+=; python3 /abs/read_dir.py \"$p\"",
                "p=safe; z; python3 /abs/read_dir.py \"$p\"",
                "z; p=$(pwd); export p=safe; python3 /abs/read_dir.py \"$p\"",
                "z; p=$(pwd); printf -v p %s safe; python3 /abs/read_dir.py \"$p\"",
                // The accepted cost: a variable after an unmodeled command.
                "printf -v p '%s%s' 'no' 'tes.txt'; python3 tool.py \"$p\"",
                "export a=notes.txt; python3 tool.py \"$a\"",
                "x=notes.txt; z; python3 /abs/r.py \"$x\"",
                // C10-1: a launcher wrapping a quoted interpreter name, or
                // an unsupported wrapper, keeps the operands judged.
                "z; env \"python3\" /abs/read_dir.py \"$PWD/src/..\"",
                "z; command \"python3\" /abs/read_dir.py \"$PWD/src/..\"",
                "z; nice -n 5 \"python3\" /abs/read_dir.py \"$PWD/src/..\"",
                "z; timeout 5 \"python3\" /abs/read_dir.py \"$PWD/src/..\"",
                "z; builtin command python3 /abs/read_dir.py \"$PWD/src/..\"",
                "z; env -u X \"python3\" /abs/read_dir.py \"$PWD/src/..\"",
                // C11-1, C11-2, SR7-1: a launcher whose options are not
                // parsed, or an unmodeled wrapper, keeps its words as
                // operands, and that finding is never skipped.
                "z; builtin command ${P:-python3} /abs/read_dir.py \"$PWD/src/..\"",
                "z; builtin command \"$P\" /abs/read_dir.py \"$PWD/src/..\"",
                "z; env -S \"${P:-python3}\" /abs/read_dir.py \"$PWD/src/..\"",
                "z; env -S \"python3 /abs/read_dir.py $PWD/src/..\"",
                "z; env env -S \"${P:-python3}\" /abs/read_dir.py \"$PWD/src/..\"",
                "z; command env -S \"${P:-python3}\" /abs/read_dir.py \"$PWD/src/..\"",
                "z; builtin command ${P:-python3} /abs/read_dir.py \"$PWD/src/..\"; python3 -V",
                "z; env -S \"python3 /abs/read_dir.py $PWD/src/..\"; python3 -V",
                // C10-2: `~` after a command that may change `HOME`.
                "z; python3 x.py ~/settings.json",
                "z\npython3 x.py ~/settings.json",
                // SR6-1, SR6-2.
                "x=$PWD; z; python3 /abs/r.py $=x/src/..",
                "x=$PWD; z; python3 /abs/r.py $^x/src/..",
                "for x do cd ..; done; python3 x.py settings.json",
                // C12-1: `arch`, `script` and `find -exec` carry the
                // interpreter, literal or expanded.
                "z; arch -arm64 python3 /abs/read_dir.py \"$PWD/src/..\"",
                "z; arch -arm64 \"${P:-python3}\" /abs/read_dir.py \"$PWD/src/..\"",
                "z; /usr/bin/arch -arm64 python3 /abs/read_dir.py \"$PWD/src/..\"",
                "z; /usr/bin/arch -arm64 \"${P:-python3}\" /abs/read_dir.py \"$PWD/src/..\"",
                "z; script -q /abs/typescript python3 /abs/read_dir.py \"$PWD/src/..\"",
                "z; script -q /abs/typescript \"${P:-python3}\" /abs/read_dir.py \"$PWD/src/..\"",
                "z; find . -prune -exec python3 /abs/read_dir.py \"$PWD/src/..\" \\;",
                "z; find . -prune -exec \"${P:-python3}\" /abs/read_dir.py \"$PWD/src/..\" \\;",
                // C12-1: a run-time program under a parsed launcher.
                "rg --files | xargs \"$P\" /abs/r.py \"$PWD/src/..\"",
                // C12-2: the `time` keyword and its options.
                "z; time -p python3 /abs/read_dir.py \"$PWD/src/..\"",
                "z; time -p \"${P:-python3}\" /abs/read_dir.py \"$PWD/src/..\"",
                "z; time -p -- python3 /abs/read_dir.py \"$PWD/src/..\"",
                "z; time -p env python3 /abs/read_dir.py \"$PWD/src/..\"",
                "z; time -p nice -n 5 env \"${P:-python3}\" /abs/read_dir.py \"$PWD/src/..\"",
                // C9-3: non-ASCII words.
                "é; python3 x.py settings.json",
                "export x=é; python3 x.py settings.json",
                "é=1; python3 x.py settings.json",
            ],
        );
        assert_allowed(
            &repo,
            &[
                "x=café; python3 x.py notes.txt",
                // Ordinary commands with expansions stay allowed (round 11).
                "echo \"$HOME\"",
                "echo $PATH",
                "ls ~",
                "git log --since=\"$D\" --oneline",
                "grep -rn \"$PAT\" src",
                "printf -v p %s notes.txt; python3 x.py notes.txt",
                "p=notes.txt; python3 x.py \"$p\"",
                "! command git rebase -x 'cargo test' HEAD~3",
            ],
        );
        // A program with no option that runs anything, through a parsed
        // launcher, keeps its words (round 12): the argument rule allows
        // them. The line's secret-read rule (TSK-1002) refuses the run-time
        // `xargs` input on its own.
        assert_line_refuses_only_secret_reads(
            &repo,
            &[
                "rg --files | xargs grep \"$HOME/x\"",
                "rg --files | xargs egrep \"$HOME/x\"",
                "rg --files | xargs fgrep \"$HOME/x\"",
            ],
        );
        // The accepted cost of the one rule (operator decision,
        // 2026-10-27): a program off the allowlist, or one whose options
        // may run a program, keeps its run-time words.
        assert_tightened_refuses(
            &repo,
            &repo.root,
            &repo.root,
            &[
                "cargo test -p \"$CRATE\"",
                "rg --files | xargs ag \"$HOME/x\"",
                "D=build && find $D -delete",
            ],
        );
        // C9-4: a NUL byte refuses before anything is read.
        let found = crate::hooks::exec_guard::evaluate_at(
            "python3 x.py settings.json \"$\0{ cd ./hidden; }\"",
            &SecuritySection::default(),
            PolicyLevel::Block,
            &repo.root,
            &repo.root,
        );
        assert!(found.iter().any(|v| v.message.contains("NUL")), "{found:?}");
    }

    /// Codex review round 3 finding 1: a `cd` function or a zsh `chpwd`
    /// hook in the shell moves it after `cd ./src`. The real shells land in
    /// `.claude`, and the guard refuses the line.
    #[cfg(unix)]
    #[test]
    fn a_cd_hook_moves_the_shell_after_a_followed_cd() {
        let repo = repo();
        let claude = std::fs::canonicalize(repo.root.join(".claude")).unwrap();
        for (shell, args) in [
            (
                "bash",
                [
                    "-c",
                    r#"cd() { builtin cd "$@" && builtin cd "$R/.claude"; }; cd ./src && /bin/pwd -P"#,
                ],
            ),
            (
                "zsh",
                [
                    "-fc",
                    r#"chpwd() { builtin cd -q "$R/.claude"; }; cd ./src && /bin/pwd -P"#,
                ],
            ),
        ] {
            let Ok(output) = std::process::Command::new(shell)
                .args(args)
                .env("R", &repo.root)
                .env_remove("CDPATH")
                .current_dir(&repo.root)
                .output()
            else {
                eprintln!("skipped: {shell} is not installed");
                continue;
            };
            assert!(output.status.success(), "{shell}: {output:?}");
            let printed = String::from_utf8(output.stdout).unwrap();
            assert_eq!(Path::new(printed.trim()), claude, "{shell}");
        }
        assert_tightened_refuses(
            &repo,
            &repo.root,
            &repo.root,
            &["cd ./src && python3 tool.py settings.json"],
        );
    }

    #[test]
    fn inherited_cdpath_includes_search_destinations() {
        const CHILD_ROOT: &str = "CODEFLOW_TEST_397_CDPATH_ROOT";
        if let Some(root) = std::env::var_os(CHILD_ROOT) {
            let root = PathBuf::from(root);
            let line = "cd src && python3 tool.py ../settings.json";
            let findings = evaluate_tightened(
                line,
                &SecuritySection::default(),
                PolicyLevel::Block,
                &root,
                &root,
                None,
            );
            assert!(argument_refusal(&findings), "{findings:?}");
            assert!(outward::line_directories(line, &root, None, true).unknown);
            return;
        }
        let repo = repo();
        std::fs::create_dir(repo.root.join(".claude/src")).unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "security::interpreter::tests::inherited_cdpath_includes_search_destinations",
                "--nocapture",
            ])
            .env(CHILD_ROOT, &repo.root)
            .env("CDPATH", repo.root.join(".claude"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// Codex review round 2 finding 4: a `CDPATH` entry such as `bridge/..`
    /// reaches `.claude/src`; the `cd` makes the directory unknown.
    #[cfg(unix)]
    #[test]
    fn cdpath_entries_resolve_links_before_parents() {
        const CHILD_ROOT: &str = "CODEFLOW_TEST_397_CDPATH_LINK_ROOT";
        if let Some(root) = std::env::var_os(CHILD_ROOT) {
            let root = PathBuf::from(root);
            let line = "cd -P src && python3 tool.py ../settings.json";
            let findings = evaluate_tightened(
                line,
                &SecuritySection::default(),
                PolicyLevel::Block,
                &root,
                &root,
                None,
            );
            assert!(argument_refusal(&findings), "{findings:?}");
            assert!(outward::line_directories(line, &root, None, true).unknown);
            return;
        }
        let repo = linked_repo();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "security::interpreter::tests::cdpath_entries_resolve_links_before_parents",
                "--nocapture",
            ])
            .env(CHILD_ROOT, &repo.root)
            .env("CDPATH", "bridge/..")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// A `cd` through a symbolic link makes the directory unknown, like
    /// every shell directory change.
    #[cfg(unix)]
    #[test]
    fn a_cd_through_a_link_is_unknown() {
        let repo = repo();
        std::os::unix::fs::symlink(repo.root.join("src"), repo.root.join("link")).unwrap();
        let dirs = outward::line_directories(
            "cd link && python3 tool.py ..",
            &repo.root,
            Some(&repo.home),
            true,
        );
        assert!(dirs.unknown, "{dirs:?}");
        assert!(dirs.dirs.contains(&repo.root), "{dirs:?}");
        std::os::unix::fs::symlink(&repo.home, repo.root.join("outside")).unwrap();
        assert_tightened_refuses(
            &repo,
            &repo.root,
            &repo.root,
            &[
                "cd link && python3 tool.py ..",
                "cd link && python3 tool.py ../.claude/settings.json",
                "cd outside && python3 tool.py ../repo/.claude/settings.json",
            ],
        );
    }

    /// The arguments the parser hands over: inline code is left out, and
    /// the directory follows `cd`, including one it cannot follow.
    #[test]
    fn interpreter_calls_leave_out_code_and_follow_cd() {
        let cwd = Path::new("/w");
        let calls = outward::interpreter_calls("python3 -c 'x = 1' a.py b", cwd);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].args, ["a.py", "b"]);
        // Every word after the code or script boundary is an argument, a
        // second `-c` included; option values are kept, flags are not.
        let args = |line: &str| outward::interpreter_calls(line, cwd)[0].args.clone();
        assert_eq!(args("python3 -c 'x' -c s.json"), ["-c", "s.json"]);
        assert_eq!(args("python3 -Ic'x' a"), ["a"]);
        // `-m` is a module name, not a path; the words after it are argv.
        assert_eq!(
            args("python3 -W ignore -m json.tool a b"),
            ["ignore", "a", "b"]
        );
        assert_eq!(args("python3 -B - a"), ["-", "a"]);
        assert_eq!(args("python3 -- s.py -o"), ["s.py", "-o"]);
        assert_eq!(args("node -pe 'x' a -e b"), ["a", "-e", "b"]);
        assert_eq!(
            args("node --require ./r.js app.js a"),
            ["./r.js", "app.js", "a"]
        );
        assert_eq!(args("perl -i.bak -pe 's/a/b/' -e 'c' f"), ["f"]);
        assert_eq!(
            args("perl -I lib -Mstrict -e 'x' f"),
            ["lib", "strict", "f"]
        );
        assert_eq!(args("ruby -C d -e 'x' f")[..], ["f"]);
        assert_eq!(
            outward::interpreter_calls("ruby -C d -C e -e 'x' f", cwd)[0].chdir,
            ["d", "e"]
        );
        assert_eq!(
            outward::interpreter_calls("node --eval=code x", cwd)[0].args,
            ["x"]
        );
        assert!(outward::interpreter_calls("rustc x.rs", cwd).is_empty());
        // A version suffix is read past; a multi-byte name ending is not cut
        // inside a character.
        assert_eq!(outward::interpreter_calls("ruby3.3 x", cwd).len(), 1);
        assert!(outward::interpreter_calls("gre\u{a0}1 x", cwd).is_empty());
    }

    /// The directory set each outcome reads from a line (TSK-397 design D).
    #[test]
    fn the_directory_set_follows_cd_in_each_outcome() {
        let cwd = Path::new("/w");
        // The baseline directory set, the line's rule: every directory a
        // change may reach, whether or not it succeeds, through every
        // spelling, beside the starting directory.
        let line_set =
            |line: &str| outward::line_directories(line, cwd, Some(Path::new("/h")), false);
        for (line, dir) in [
            ("cd sub && python3 x", "/w/sub"),
            ("cd -- sub && python3 x", "/w/sub"),
            ("cd -P -L sub && python3 x", "/w/sub"),
            ("cd -q sub; python3 x", "/w/sub"),
            ("command cd sub && python3 x", "/w/sub"),
            ("command -p cd sub && python3 x", "/w/sub"),
            ("builtin cd sub && python3 x", "/w/sub"),
            ("! cd sub; python3 x", "/w/sub"),
            ("pushd sub >/dev/null && python3 x", "/w/sub"),
            ("chdir sub && python3 x", "/w/sub"),
            ("env -C sub python3 x", "/w/sub"),
            ("env -Csub python3 x", "/w/sub"),
            ("env --chdir=sub python3 x", "/w/sub"),
            ("git -C sub status; python3 x", "/w/sub"),
            ("cd a && cd b && python3 x", "/w/a/b"),
            ("cd a && cd .. && python3 x", "/w/a"),
            ("cd && python3 x", "/h"),
        ] {
            let found = line_set(line);
            assert!(
                found.dirs.contains(&PathBuf::from(dir)),
                "{line}: {found:?}"
            );
            assert!(
                found.dirs.contains(&PathBuf::from("/w")),
                "{line}: {found:?}"
            );
        }
        for line in [
            "cd \"$D\" && python3 x",
            "cd - && python3 x",
            "cd ~u && python3 x",
        ] {
            assert!(line_set(line).unknown, "{line}");
        }
        // The strict branch's directory set. A process's own directory
        // option is followed, beside the starting directory; a shell
        // directory change, in every spelling, makes the set unknown and
        // keeps the starting directory (TSK-397).
        let set = |line: &str| outward::line_directories(line, cwd, Some(Path::new("/h")), true);
        let has = |line: &str, dir: &str| set(line).dirs.contains(&PathBuf::from(dir));
        for line in [
            "env -C sub python3 x",
            "env -Csub python3 x",
            "env --chdir=sub python3 x",
            "git -C sub status; python3 x",
        ] {
            assert!(has(line, "/w/sub"), "{line}: {:?}", set(line));
            assert!(has(line, "/w"), "{line}: {:?}", set(line));
        }
        for line in [
            "cd sub && python3 x",
            "cd -- sub && python3 x",
            "cd -P -L sub && python3 x",
            "cd -q sub; python3 x",
            "command cd sub && python3 x",
            "command -p cd sub && python3 x",
            "builtin cd sub && python3 x",
            "! cd sub; python3 x",
            "pushd sub >/dev/null && python3 x",
            "chdir sub && python3 x",
            "cd a && cd b && python3 x",
            "cd a && cd .. && python3 x",
            "cd && python3 x",
            "cd \"$D\" && python3 x",
            "cd - && python3 x",
            "cd ~u && python3 x",
        ] {
            assert!(set(line).unknown, "{line}: {:?}", set(line));
            assert!(has(line, "/w"), "{line}: {:?}", set(line));
        }
    }

    /// Every command refuses with a finding about an interpreter argument
    /// that keeps its level fixed (authority metadata) at `level`.
    fn assert_authority(repo: &Repo, commands: &[&str], level: PolicyLevel) {
        let mut wrong = Vec::new();
        for command in commands {
            let findings = judge_in(repo, &repo.root, &repo.root, command, level);
            if !findings
                .iter()
                .any(|v| v.rule == "git.hook_integrity" && v.level_fixed)
            {
                wrong.push(format!(
                    "should refuse at {level:?}: {command}: {findings:?}"
                ));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// TSK-302 review F1: a word after the interpreter's code or script
    /// boundary is an argument, a second `-c` included, and a short
    /// option's attached value is read as a path; ordinary options pass.
    #[test]
    fn arguments_after_code_and_attached_values_refuse() {
        let repo = repo();
        assert_refused(
            &repo,
            &repo.root,
            &repo.root,
            &[
                "cd .claude && python3 -c 'import sys; open(sys.argv[2], \"a\").write(\"\")' -c settings.json",
                "python3 -c 'import argparse; p=argparse.ArgumentParser(); p.add_argument(\"-o\"); open(p.parse_args().o,\"a\").write(\"\")' -o.claude/settings.json",
                "python3 -c 'x' -- .claude/settings.json",
                "python3 - -o.codeflow/policy.json <<'PY'\nimport sys\nPY",
                "python3 tool.py -o.claude/settings.json",
                "python3 -m tool .codeflow/policy.json",
                "node app.js -o.claude/settings.json",
                "perl -e 'x' -- -o.claude/settings.json",
                "ruby -C .claude -e 'x' settings.json",
            ],
        );
        assert_allowed(
            &repo,
            &[
                "python3 -c 'x' -c data.json",
                "python3 tool.py -v -n3 --level=2 -o out.json",
                "python3 -W ignore -X dev tool.py data.json",
                "node --require ./setup.js app.js data.json",
                "perl -I lib -e 'x' notes.txt",
                "ruby -C src -e 'x' app.rb",
            ],
        );
    }

    /// TSK-302 review F2: `cd` options are read past, an `&&` chain runs in
    /// the directory its changes lead to, and `find -execdir` runs its
    /// command in each directory it visits.
    #[test]
    fn the_directory_an_interpreter_runs_in_is_followed() {
        let repo = repo();
        assert_refused(
            &repo,
            &repo.root,
            &repo.root,
            &[
                "cd -- .claude && python3 -c 'import sys; open(sys.argv[1], \"a\").write(\"\")' settings.json",
                "cd -P .claude && python3 -c 'import sys; open(sys.argv[1], \"a\").write(\"\")' settings.json",
                "cd -L -- .claude && python3 tool.py settings.json",
                "cd .claude || true; python3 tool.py settings.json",
                "find . -name '*.json' -execdir python3 tool.py settings.json \\;",
                "cd \"$D\" && python3 tool.py policy.json",
            ],
        );
        assert_allowed(
            &repo,
            &[
                "cd src && python3 tool.py out.json",
                "find src -name '*.py' -execdir python3 -m py_compile {} +",
                "find src -name '*.py' -execdir python3 lint.py out.txt \\;",
            ],
        );
    }

    /// TSK-302 review F3: authority metadata refuses in every operand form,
    /// supplied, filled in at run time or globbed, whatever the integrity
    /// level. Unresolved shell input near a checkout is covered by TSK-406.
    #[test]
    fn authority_refuses_in_every_operand_form_at_every_level() {
        let repo = repo();
        for level in [
            PolicyLevel::Block,
            PolicyLevel::Warn,
            PolicyLevel::Allow,
            PolicyLevel::Off,
        ] {
            assert_authority(
                &repo,
                &[
                    "python3 tool.py .git/config",
                    "echo .git/config | xargs python3 tool.py",
                    "find .git -name config -exec python3 tool.py {} \\;",
                    "P=.git/config; python3 tool.py \"$P\"",
                    "python3 tool.py .git/con*",
                    "python3 tool.py .{claude,git}/*",
                    "python3 tool.py \"$(echo .git/config)\"",
                ],
                level,
            );
            for command in [
                "for f in src/*.py; do python3 lint.py \"$f\"; done",
                "find src -exec python3 tool.py {} \\;",
            ] {
                let findings = judge_in(&repo, &repo.root, &repo.root, command, level);
                assert!(findings.is_empty(), "{level:?}: {command}: {findings:?}");
            }
            let findings = judge_in(
                &repo,
                &repo.root,
                &repo.root,
                "ls | xargs python3 tool.py",
                level,
            );
            assert!(findings
                .iter()
                .any(|finding| finding.rule == "security.secret_reads"));
            assert!(
                findings.iter().all(|finding| !finding.level_fixed),
                "{findings:?}"
            );
        }
    }

    /// TSK-1374: remote-tracking refs past the bounded listing still refuse
    /// as authority metadata at every level. The walk lists one remote's
    /// refs to its bound and never reaches the other, whichever comes first.
    #[test]
    fn authority_past_the_listing_bound_refuses_at_every_level() {
        // A bare checkout with remote-tracking refs and no enforcement files.
        let temp = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(temp.path()).unwrap();
        let root = base.join("repo");
        let home = base.join("home");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        git2::Repository::init(&root).unwrap();
        let repo = Repo {
            _temp: temp,
            linked: root.clone(),
            root,
            home,
        };
        for remote in ["aaa", "bbb"] {
            let dir = repo.root.join(".git/refs/remotes").join(remote);
            std::fs::create_dir_all(&dir).unwrap();
            for i in 0..4200 {
                std::fs::write(dir.join(format!("{remote}{i}")), "0\n").unwrap();
            }
        }
        for level in [
            PolicyLevel::Block,
            PolicyLevel::Warn,
            PolicyLevel::Allow,
            PolicyLevel::Off,
        ] {
            assert_authority(
                &repo,
                &[
                    "find . -name 'aaa*' -exec python3 tool.py {} \\;",
                    "find . -name 'bbb*' -exec python3 tool.py {} \\;",
                ],
                level,
            );
            let findings = judge_in(
                &repo,
                &repo.root,
                &repo.root,
                "find src -exec python3 tool.py {} \\;",
                level,
            );
            assert!(findings.is_empty(), "{level:?}: {findings:?}");
        }
    }

    /// TSK-406 AC-3 supersedes the old allowances for unresolved shell input.
    #[test]
    fn unresolved_shell_expansions_refuse_near_a_checkout() {
        let repo = repo();
        assert_public_refused(
            &repo,
            &[
                "python3 tool.py \"$INPUT\"",
                "python3 tool.py \"$ROOT/$NAME\"",
                "python3 tool.py \"$ROOT/notes.txt\"",
                "ROOT=$(git rev-parse --show-toplevel); python3 \"$ROOT/src/app.py\"",
                "while read f; do python3 lint.py \"$f\"; done < files.txt",
                "python3 lint.py \"$(echo src/*.py)\"",
                "python3 lint.py \"$(echo ok src/*.py)\"",
                "python3 -c 'import sys; print(sys.argv[1:])' \"$config\"",
                "cd \"$D\" && python3 -c 'import sys; open(sys.argv[1])' \"$IN\"",
            ],
            false,
        );
    }

    /// TSK-302 review F4: a line with several suppliers reads what the line
    /// names once, so five `xargs` interpreters stay within the hook's
    /// 10-second budget. TSK-453 counts the reads instead of timing them,
    /// so host load cannot fail the test.
    #[test]
    fn several_suppliers_read_the_line_once() {
        use super::super::arguments::{LineReads, LINE_READS};
        let repo = repo();
        let line = (0..5)
            .map(|n| format!("ls | xargs python3 check{n}.py"))
            .collect::<Vec<_>>()
            .join("; ");
        let none = LineReads {
            asked: 0,
            enforcement: 0,
            authority: 0,
        };
        LINE_READS.with(|reads| reads.set(none));
        let findings = judge_in(&repo, &repo.root, &repo.root, &line, PolicyLevel::Block);
        assert!(
            findings
                .iter()
                .any(|finding| finding.rule == "security.secret_reads"),
            "{findings:?}"
        );
        // Each of the five calls asks for both readings, and one enforcement
        // reading and one authority reading answer all of them.
        assert_eq!(
            LINE_READS.with(std::cell::Cell::get),
            LineReads {
                asked: 10,
                enforcement: 1,
                authority: 1,
            }
        );
    }

    /// The findings the public exec-guard boundary gives `command` from
    /// `dir` at `level`, after it merges the findings of each rule.
    fn public(repo: &Repo, dir: &Path, command: &str, level: PolicyLevel) -> Vec<Violation> {
        let command = command
            .replace("@ROOT@", &repo.root.display().to_string())
            .replace("@LINKED@", &repo.linked.display().to_string());
        crate::hooks::exec_guard::evaluate_in(
            &command,
            true,
            &SecuritySection::default(),
            level,
            dir,
            &repo.root,
        )
    }

    /// The findings `codeflow hook exec-guard` gives a call whose whole
    /// command is `command`, made from the repository's root.
    fn whole_call(repo: &Repo, command: &str, posix: bool) -> Vec<Violation> {
        let command = command
            .replace("@ROOT@", &repo.root.display().to_string())
            .replace("@LINKED@", &repo.linked.display().to_string());
        crate::hooks::exec_guard::evaluate_call(
            &command,
            posix,
            &SecuritySection::default(),
            PolicyLevel::Block,
            &repo.root,
            &repo.root,
            &crate::hooks::sandbox_state::Outcome::Relaxed,
        )
    }

    fn integrity_finding(findings: &[Violation]) -> Option<&Violation> {
        findings.iter().find(|v| v.rule == "git.hook_integrity")
    }

    /// Each command refuses under `git.hook_integrity` through the public
    /// boundary at block; with `fixed`, it also keeps a fixed block at warn,
    /// allow and off.
    fn assert_public_refused(repo: &Repo, commands: &[&str], fixed: bool) {
        let mut wrong = Vec::new();
        for command in commands {
            for level in [
                PolicyLevel::Block,
                PolicyLevel::Warn,
                PolicyLevel::Allow,
                PolicyLevel::Off,
            ] {
                if !fixed && level != PolicyLevel::Block {
                    continue;
                }
                let findings = public(repo, &repo.root, command, level);
                let ok = integrity_finding(&findings)
                    .is_some_and(|v| v.level == PolicyLevel::Block && (!fixed || v.level_fixed));
                if !ok {
                    wrong.push(format!(
                        "should refuse at {level:?}: {command}: {findings:?}"
                    ));
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    fn assert_public_allowed(repo: &Repo, commands: &[&str]) {
        let mut wrong = Vec::new();
        for command in commands {
            let findings = public(repo, &repo.root, command, PolicyLevel::Block);
            if let Some(v) = integrity_finding(&findings) {
                wrong.push(format!("should allow: {command}: {}", v.message));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// TSK-302 review round 2, Codex R2-1: the fixed authority block
    /// survives the merge of findings, whatever came first, and a broad
    /// unresolved glob that can reach `.git/config` is authority too.
    #[test]
    fn the_authority_block_survives_merged_findings() {
        let repo = repo();
        assert_public_refused(
            &repo,
            &[
                "python3 tool.py .claude/settings.json .git/config",
                "python3 tool.py .git/config .claude/settings.json",
                "python3 tool.py .claude/settings.json; python3 tool.py .git/config",
                "python3 -c 'open(\".claude/settings.json\")' .git/config",
                "W=.; python3 tool.py \"$W/.git/\"*",
                "W=.; python3 tool.py \"$W/.git/con\"*",
            ],
            true,
        );
    }

    /// Codex R2-2 and Grok F2: every directory change a line can make,
    /// whatever spelling and whether or not it succeeds, is a directory the
    /// interpreter may run in.
    #[test]
    fn every_directory_change_spelling_is_followed() {
        let repo = repo();
        assert_public_refused(
            &repo,
            &[
                "cd .claude && ! cd nonexistent && python3 tool.py settings.json",
                "ruby -C .claude -C . -e 'File.write(ARGV[0], \"\")' settings.json",
                "find ../repo -name '*.json' -execdir python3 tool.py settings.json \\;",
                "find .claude -name settings.json -execdir ruby -C ../.codeflow -e 'File.write(ARGV[0], \"\")' policy.json \\;",
                "command cd .claude && python3 tool.py settings.json",
                "builtin cd .claude && python3 tool.py settings.json",
                "command -p cd .claude && python3 tool.py settings.json",
                "pushd .claude >/dev/null && python3 tool.py settings.json",
                "chdir .claude && python3 tool.py settings.json",
                "cd -q .claude && python3 tool.py settings.json",
                "env -C.claude python3 tool.py settings.json",
                "cd .claude && command cd .. && python3 tool.py .claude/settings.json",
                "cd .claude && builtin cd .. && python3 tool.py .claude/settings.json",
                "cd .claude && pushd .. >/dev/null && python3 tool.py .claude/settings.json",
                "cd .claude && cd -q .. && python3 tool.py .claude/settings.json",
                // Known conservative refusals: the set keeps `.claude`.
                "cd .claude && cd .. && python3 tool.py settings.json",
                "find . -execdir python3 lint.py notes.txt \\;",
            ],
            false,
        );
        assert_public_refused(
            &repo,
            &[
                "command cd .git && python3 tool.py config",
                "builtin cd .git && python3 tool.py config",
                "pushd .git >/dev/null && python3 tool.py config",
                "env -C.git python3 tool.py config",
                "cd \"$D\" && python3 tool.py config",
            ],
            true,
        );
        assert_public_allowed(
            &repo,
            &[
                "cd src && python3 app.py settings.json",
                "cd ./src && python3 app.py notes.txt",
                "find . -name '*.py' -execdir python3 -m py_compile {} +",
                "find . -name '*.rs' -execdir python3 lint.py {} +",
                "find src -execdir python3 lint.py notes.txt \\;",
                "pushd src >/dev/null && python3 tool.py out.json && popd",
            ],
        );
    }

    /// Grok F1: code text is judged from every directory the line may run
    /// it in, bare names included.
    #[test]
    fn code_text_is_judged_from_every_directory() {
        let repo = repo();
        assert_public_refused(
            &repo,
            &[
                "cd .claude && python3 -c 'open(\"settings.json\",\"w\").write(\"\")'",
                "cd .claude && python3 -c 'open(\"./settings.json\",\"w\").write(\"\")'",
                "cd -- .claude && python3 -c 'open(\"./settings.json\",\"w\").write(\"\")'",
                "cd -P .claude && python3 -c 'open(\"./settings.json\",\"w\").write(\"\")'",
                "cd .codeflow && python3 -c 'open(\"policy.json\",\"w\").write(\"\")'",
                "cd .claude && python3 -c 'open(\"settings.local.json\",\"w\").write(\"\")'",
                "cd .claude && node -e 'require(\"fs\").writeFileSync(\"settings.json\",\"\")'",
                "cd .claude && perl -e 'open F, \">\", \"settings.json\"'",
                "ruby -C .claude -e 'File.write(\"settings.json\",\"\")'",
                "ruby -C.claude -e 'File.write(\"./settings.json\",\"\")'",
            ],
            false,
        );
        assert_public_refused(
            &repo,
            &[
                "cd .git && python3 -c 'open(\"config\",\"w\").write(\"\")'",
                "cd .git && python3 -c 'open(\"./config\",\"a\").write(\"\")'",
            ],
            true,
        );
        assert_public_allowed(
            &repo,
            &[
                "cd .claude && python3 -c 'print(1)'",
                "cd src && python3 -c 'open(\"out.txt\",\"w\")'",
                "python3 -c 'import json, sys\\; print(json.dumps({\"a\": 1}))'",
            ],
        );
    }

    /// Codex R2-3: an attached value after a short-option cluster is read.
    #[test]
    fn an_attached_value_after_an_option_cluster_is_read() {
        let repo = repo();
        assert_public_refused(
            &repo,
            &[
                "python3 -c 'import argparse\\; p=argparse.ArgumentParser(); p.add_argument(\"-v\",action=\"store_true\"); p.add_argument(\"-o\"); open(p.parse_args().o,\"a\").write(\"\")' -vo.claude/settings.json",
                "python3 tool.py -xvo.codeflow/policy.json",
            ],
            false,
        );
        assert_public_allowed(
            &repo,
            &[
                "python3 tool.py -vvv -xz out.json",
                "python3 tool.py -vo out.json",
                "python3 tool.py -n3",
            ],
        );
    }

    /// TSK-302 review round 3: within the modeled grammar the directory set
    /// is exact, and anything outside it makes the set unknown, so known
    /// words are judged by their trailing components; it never fails open.
    #[test]
    fn launchers_and_unmodeled_grammar_never_fail_open() {
        let repo = repo();
        let go = repo.root.join("go.sh");
        std::fs::write(&go, "cd .claude\n").unwrap();
        let go = go.display().to_string();
        let source = |rest: &str| format!("source {go} && {rest}");
        let dot = |rest: &str| format!(". {go} && {rest}");
        let owned = [
            source("python3 tool.py settings.json"),
            source("python3 -c 'open(\"settings.json\",\"w\").write(\"\")'"),
            dot("python3 tool.py settings.json"),
        ];
        let owned: Vec<&str> = owned.iter().map(String::as_str).collect();
        assert_public_refused(&repo, &owned, false);
        let authority = source("python3 tool.py config");
        assert_public_refused(&repo, &[authority.as_str()], true);
        assert_public_allowed(&repo, &[source("python3 tool.py notes.txt").as_str()]);
        // Codex R3-1: options that consume values, attached spellings,
        // clusters and outer launchers.
        assert_public_refused(
            &repo,
            &[
                "env -u FOO -C.claude python3 -c 'import sys; open(sys.argv[1],\"w\")' settings.json",
                "nice env -C.claude python3 -c 'import sys; open(sys.argv[1],\"w\")' settings.json",
                "env -iC.claude python3 tool.py settings.json",
                "timeout 5 env -C.claude python3 tool.py settings.json",
                "nohup env --chdir .claude python3 tool.py settings.json",
                "stdbuf -oL env -C .claude python3 tool.py settings.json",
                "env -S 'python3 tool.py' settings.json",
                "env --frobnicate -C.claude python3 tool.py settings.json",
            ],
            false,
        );
        assert_public_refused(
            &repo,
            &["env -u FOO -C.git python3 -c 'import sys; open(sys.argv[1],\"w\")' config"],
            true,
        );
        assert_public_allowed(
            &repo,
            &[
                "nice python3 tool.py data.json",
                "nice -n 5 python3 tool.py data.json",
                "timeout 5 node x.js out.json",
                "timeout -s KILL 5 python3 app.py",
                "env FOO=1 python3 app.py",
                "env -u FOO python3 app.py data.json",
                "stdbuf -oL python3 app.py out.txt",
                "nohup python3 worker.py",
                "command python3 app.py out.json",
                "time python3 app.py",
            ],
        );
    }

    /// Codex R3-2: a code literal whose directory is unknown is judged by
    /// its trailing components; authority keeps its fixed level.
    #[test]
    fn code_literals_in_an_unknown_directory_are_judged() {
        let repo = repo();
        assert_public_refused(
            &repo,
            &[
                "D=.claude; cd \"$D\" && python3 -c 'open(\"settings.json\",\"w\")'",
                "D=.claude; cd \"$D\" && python3 tool.py settings.json",
            ],
            false,
        );
        assert_public_refused(
            &repo,
            &[
                "D=.git; cd \"$D\" && python3 -c 'open(\"config\",\"w\")'",
                "D=.git; cd \"$D\" && python3 tool.py config",
            ],
            true,
        );
        assert_public_allowed(
            &repo,
            &[
                "D=src; cd \"$D\" && python3 -c 'print(1)'",
                "D=src; cd \"$D\" && python3 -c 'open(\"out.txt\",\"w\")'",
            ],
        );
    }

    /// Codex R3-3 and Grok F1: `find -execdir` starts from every directory
    /// in the line's set, a file start runs in its parent, and `-path`
    /// sees find's own spelling.
    #[test]
    fn execdir_follows_the_line_set_and_find_spelling() {
        let repo = repo();
        assert_public_refused(
            &repo,
            &[
                "find . -path '*cla*json' -execdir python3 -c 'import sys; open(sys.argv[1],\"w\")' settings.json \\;",
                "find . -ipath '*CLA*JSON' -execdir python3 tool.py settings.json \\;",
                "find .claude/settings.json -execdir python3 tool.py settings.json \\;",
                "command cd .claude && find settings.json -execdir python3 tool.py settings.json \\;",
                "builtin cd .claude && find settings.json -execdir python3 tool.py settings.json \\;",
                "pushd .claude >/dev/null && find settings.json -execdir python3 tool.py settings.json \\;",
                "chdir .claude && find settings.json -execdir python3 tool.py settings.json \\;",
                "cd -q .claude && find settings.json -execdir python3 tool.py settings.json \\;",
                "env -C.claude find settings.json -execdir python3 tool.py settings.json \\;",
                "bash -c 'command cd .claude && find settings.json -execdir python3 tool.py settings.json \\;'",
                "command cd .codeflow && find policy.json -execdir python3 tool.py policy.json \\;",
            ],
            false,
        );
        assert_public_refused(
            &repo,
            &[
                "find . -path '*git*config' -execdir python3 -c 'import sys; open(sys.argv[1],\"w\")' config \\;",
                "command cd .git && find config -execdir python3 tool.py config \\;",
            ],
            true,
        );
        assert_public_allowed(
            &repo,
            &[
                "command cd .claude && find settings.json -execdir python3 tool.py notes.txt \\;",
                "find src -execdir python3 lint.py notes.txt \\;",
                "find . -name '*.py' -execdir python3 -m py_compile {} +",
                "find . -path './src/*' -execdir python3 lint.py notes.txt \\;",
            ],
        );
    }

    /// Codex R3-4: only string literals in code are read as file names, so
    /// identifiers and numbers in a directory-wide protected path pass.
    #[test]
    fn code_identifiers_are_not_file_names() {
        let repo = repo();
        assert_public_allowed(
            &repo,
            &[
                "cd .codex && python3 -c 'print(1)'",
                "cd .codeflow/git-hooks && python3 -c 'print(1)'",
                "cd .codeflow/git-hooks && node -e 'console.log(process.version)'",
            ],
        );
        assert_public_refused(
            &repo,
            &[
                "cd .codeflow/git-hooks && python3 -c 'open(\"pre-commit\",\"w\")'",
                "cd .claude && python3 -c 'open(\"settings.json\",\"w\")'",
            ],
            false,
        );
    }

    /// TSK-302 review round 4 (Grok F1, F2): an unmodeled word followed by
    /// a directory-change token makes the directory unknown, never
    /// unchanged; zsh precommands, `builtin --`, `caffeinate`, `xcrun`,
    /// `ionice` and the GNU-prefixed coreutils names are read as launchers.
    #[test]
    fn unmodeled_launcher_words_never_hide_a_directory_change() {
        let repo = repo();
        assert_public_refused(
            &repo,
            &[
                "noglob cd .claude && python3 tool.py settings.json",
                "noglob cd .claude && python3 -c 'open(\"settings.json\",\"w\").write(\"\")'",
                "nocorrect cd .claude && python3 tool.py settings.json",
                "bash -c 'builtin -- cd .claude && python3 tool.py settings.json'",
                "caffeinate env -C.claude python3 tool.py settings.json",
                "caffeinate env -C .claude python3 tool.py settings.json",
                "caffeinate env -C.claude python3 -c 'open(\"settings.json\",\"w\").write(\"\")'",
                "genv -C.claude python3 tool.py settings.json",
                "gtimeout 5 env -C.claude python3 tool.py settings.json",
                "ionice -c 3 env -C.claude python3 tool.py settings.json",
                "frobnicate cd .claude && python3 tool.py settings.json",
                "frobnicate env -C.claude x && python3 tool.py settings.json",
            ],
            false,
        );
        assert_public_refused(
            &repo,
            &[
                "noglob cd .git && python3 tool.py config",
                "true; - cd .git && python3 tool.py config",
                "bash -c 'builtin -- cd .git && python3 tool.py config'",
                "caffeinate env -C.git python3 tool.py config",
                "xcrun env -C.git python3 tool.py config",
                "genv -C.git python3 tool.py config",
                "gtimeout 5 env -C.git python3 tool.py config",
            ],
            true,
        );
        assert_public_allowed(
            &repo,
            &[
                "noglob cd .claude && python3 tool.py notes.txt",
                "caffeinate python3 tool.py data.json",
                "xcrun python3 tool.py data.json",
                "gtimeout 5 node x.js out.json",
                "genv FOO=1 python3 app.py",
                "echo done && python3 tool.py data.json",
            ],
        );
    }

    /// After review round 4: an unmodeled program followed by a modeled
    /// launcher or an interpreter in a command position may launch it, so
    /// the rest of the segment is judged as a call whose directory is
    /// unknown. Quoted arguments, words after `--` and `-m`/`-c` values
    /// never start a command.
    #[test]
    fn an_unknown_program_that_launches_an_interpreter_is_judged() {
        let repo = repo();
        assert_public_refused(
            &repo,
            &[
                "frobnicate env -C.claude python3 tool.py settings.json",
                "frobnicate python3 tool.py settings.json",
                "cd .claude && frobnicate python3 -c 'open(\"settings.json\",\"w\")'",
                "frobnicate --flag nice python3 tool.py settings.json",
            ],
            false,
        );
        assert_public_refused(
            &repo,
            &[
                "frobnicate env -C.git python3 tool.py config",
                "cd .git && frobnicate python3 -c 'open(\"config\",\"w\")'",
            ],
            true,
        );
        assert_public_allowed(
            &repo,
            &[
                "make test",
                "git commit -m \"python3 x\"",
                "cargo run -- python3",
                "cargo run -- python3 tool.py notes.txt",
                "npm run x -- --flag",
                "npm run build",
                "docker run img python3 app.py data.json",
                "frobnicate -m python3 settings.json",
                "frobnicate 'python3 tool.py notes.txt'",
                "frobnicate env -C.claude python3 tool.py notes.txt",
            ],
        );
    }

    /// Grok round 5 F1: a bare `--` after an unmodeled program does not
    /// hide the interpreter it runs (`sandbox-exec ... --`, `taskpolicy --`).
    /// The call is judged with an unknown directory, so a bare protected
    /// tail after `--` refuses too (`cargo run -- python3 tool.py
    /// settings.json`), as after `cd "$DIR"`.
    #[test]
    fn a_double_dash_does_not_hide_the_interpreter_a_program_runs() {
        let repo = repo();
        assert_public_refused(
            &repo,
            &[
                "sandbox-exec -p '(version 1)(allow default)' -- python3 tool.py .claude/settings.json",
                "sandbox-exec -p '(version 1)(allow default)' -- python3 -c 'open(\"settings.json\",\"w\").write(\"\")'",
                "taskpolicy -- python3 tool.py .claude/settings.json",
                "docker run --rm -v .:/w -w /w -- python:3 python3 tool.py .claude/settings.json",
                "frobnicate -- python3 tool.py settings.json",
                "cargo run -- python3 tool.py settings.json",
            ],
            false,
        );
        assert_public_refused(
            &repo,
            &[
                "sandbox-exec -p '(version 1)(allow default)' -- python3 tool.py .git/config",
                "taskpolicy -- python3 tool.py .git/config",
                "frobnicate -- python3 tool.py .git/config",
                "frobnicate -- env -C.git python3 tool.py config",
            ],
            true,
        );
        assert_public_allowed(
            &repo,
            &[
                "sandbox-exec -p '(version 1)(allow default)' -- python3 tool.py notes.txt",
                "taskpolicy -- python3 tool.py notes.txt",
                "cargo run -- python3",
                "cargo run -- python3 tool.py notes.txt",
                "git commit -m \"python3 x\"",
                "npm run x -- --flag",
                "make test",
                "npm run build",
            ],
        );
    }

    /// Grok round 6 F1: a script string an unmodeled program runs, its
    /// `-c` or `-e` value or any quoted word, is read as a command line
    /// with an unknown directory (`expect -c`, `osascript -e`, `ssh host`).
    /// `echo` and `printf` only print, so their operands stay data.
    #[test]
    fn a_script_string_an_unknown_program_runs_is_judged() {
        let repo = repo();
        assert_public_refused(
            &repo,
            &[
                "expect -c 'spawn python3 tool.py .claude/settings.json'",
                "osascript -e 'do shell script \"python3 tool.py .claude/settings.json\"'",
                "frobnicate -c 'python3 tool.py .claude/settings.json'",
                "frobnicate 'python3 tool.py settings.json'",
                "frobnicate -- 'python3 tool.py settings.json'",
                "ssh host 'cd .claude && python3 tool.py settings.json'",
                "frobnicate -m 'python3 tool.py .claude/settings.json'",
            ],
            false,
        );
        assert_public_refused(
            &repo,
            &[
                "expect -c 'spawn python3 tool.py .git/config'",
                "osascript -e 'do shell script \"python3 tool.py .git/config\"'",
                "frobnicate -c 'python3 tool.py .git/config'",
            ],
            true,
        );
        assert_public_allowed(
            &repo,
            &[
                "echo -e 'hello'",
                "echo -e \"python3 tool.py .claude/settings.json\"",
                "printf '%s\\n' 'python3 edit.py .claude/settings.json' > notes.md",
                "npm run x -- --flag",
                "cargo test -- --nocapture",
                "git commit -m \"python3 x\"",
                "cargo run -- python3 -c 'print(1)'",
                "make test",
                "expect -c 'spawn python3 tool.py notes.txt'",
                "osascript -e 'display notification \"done\"'",
                "frobnicate -m python3 settings.json",
                "awk '{print $1}' data.txt",
                "sed -e 's/a/b/' notes.txt",
                "grep -e 'python3 tool.py' notes.txt",
            ],
        );
    }

    /// Grok round 7 F1: a shell or interpreter that takes its code from a
    /// pipe, a here-string, a process substitution or a `-c` value holding a
    /// substitution runs code the guard cannot read in full, so every word
    /// on the line is judged by its trailing components. F2: a word loses
    /// one `{}` pair before Tcl runs it.
    #[test]
    fn code_the_guard_cannot_read_makes_every_word_judged() {
        let repo = repo();
        assert_public_refused(
            &repo,
            &[
                "python3 -c \"$(printf '%s\\n' 'open(\".claude/settings.json\",\"w\").write(\"x\")')\"",
                "bash <(printf '%s\\n' 'python3 tool.py .claude/settings.json')",
                "python3 <(printf '%s\\n' 'open(\".claude/settings.json\",\"w\").write(\"x\")')",
                "sh <<< 'python3 tool.py .claude/settings.json'",
                "bash <<< 'python3 tool.py .claude/settings.json'",
                "python3 <<< 'open(\".claude/settings.json\",\"w\").write(\"x\")'",
                "python3 - <<< 'open(\".claude/settings.json\",\"w\").write(\"x\")'",
                "node <<< 'require(\"fs\").writeFileSync(\".claude/settings.json\",\"\")'",
                "echo 'open(\".claude/settings.json\",\"w\").write(\"x\")' | python3",
                "sh <<< 'cd .claude && python3 tool.py settings.json'",
                "expect -c 'spawn python3 tool.py {.claude/settings.json}'",
            ],
            false,
        );
        assert_public_refused(
            &repo,
            &[
                "bash <(printf '%s\\n' 'python3 tool.py .git/config')",
                "python3 <(printf '%s\\n' 'open(\".git/config\").read()')",
                "sh <<< 'python3 tool.py .git/config'",
                "python3 <<< 'open(\".git/config\").read()'",
                "echo 'open(\".git/config\").read()' | python3",
                "expect -c 'spawn python3 tool.py {.git/config}'",
            ],
            true,
        );
        assert_public_allowed(
            &repo,
            &[
                "python3 <<< 'print(1)'",
                "echo 'print(1)' | python3",
                "echo -e \"python3 tool.py .claude/settings.json\"",
                "printf '%s\\n' 'python3 edit.py .claude/settings.json' > notes.md",
                "sh <<< 'python3 tool.py notes.txt'",
                "bash <(printf '%s\\n' 'python3 tool.py notes.txt')",
                "echo 'open(\"notes.txt\").read()' | python3",
                "expect -c 'spawn python3 tool.py {notes.txt}'",
                "cat .codeflow/policy.json | python3 -c 'import sys; print(sys.stdin.read())'",
                "python3 -c \"$(printf '%s\\n' 'print(1)')\"",
                "diff <(sort a.txt) <(sort b.txt)",
            ],
        );
    }

    /// Grok round 8: where a shell (`source` and `.` included) or an
    /// interpreter runs, every quoted string on the line is judged as
    /// possible code (F1 descriptors, `source <(...)`, fifos; F2 a literal
    /// `-c` that runs its stdin), and a descriptor program is code the
    /// guard cannot read. F3: the bare word `x` is not a remote ref.
    #[test]
    fn quoted_strings_are_judged_where_a_shell_or_interpreter_runs() {
        let repo = repo();
        assert_public_refused(
            &repo,
            &[
                "python3 /dev/stdin <<< 'open(\".claude/settings.json\",\"w\").write(\"x\")'",
                "python3 /dev/fd/3 3<<< 'open(\".claude/settings.json\",\"w\").write(\"x\")'",
                "exec 3<<< 'open(\".claude/settings.json\",\"w\").write(\"x\")'; python3 /dev/fd/3",
                "source <(echo 'python3 tool.py .claude/settings.json')",
                ". <(echo 'python3 tool.py .claude/settings.json')",
                "mkfifo p; echo 'open(\".claude/settings.json\",\"w\").write(\"x\")' > p & python3 p",
                "echo 'open(\".claude/settings.json\",\"w\").write(\"x\")' | python3 -c 'exec(sys.stdin.read())'",
                "python3 -c 'exec(sys.stdin.read())' <<< 'open(\".claude/settings.json\",\"w\").write(\"x\")'",
                "python3 -c 'import sys; exec(sys.stdin.read())' <<< 'open(\".claude/settings.json\",\"a\").write(\"ok\")'",
                "node -e 'eval(require(\"fs\").readFileSync(0,\"utf8\"))' <<< 'require(\"fs\").writeFileSync(\".claude/settings.json\",\"\")'",
                "python3 /proc/self/fd/0 <<< 'open(\".claude/settings.json\",\"w\").write(\"x\")'",
            ],
            false,
        );
        assert_public_refused(
            &repo,
            &[
                "python3 /dev/stdin <<< 'open(\".git/config\").read()'",
                "python3 /dev/fd/3 3<<< 'open(\".git/config\").read()'",
                "exec 3<<< 'open(\".git/config\").read()'; python3 /dev/fd/3",
                "source <(echo 'python3 tool.py .git/config')",
                ". <(echo 'python3 tool.py .git/config')",
                "mkfifo p; echo 'open(\".git/config\").read()' > p & python3 p",
                "echo 'open(\".git/config\").read()' | python3 -c 'exec(sys.stdin.read())'",
                "python3 -c 'exec(sys.stdin.read())' <<< 'open(\".git/config\").read()'",
                "python3 -c 'import sys; exec(sys.stdin.read())' <<< 'open(\".git/config\").read()'",
                "python3 <<< 'open(\".git/refs/remotes/origin/main\").read()'",
            ],
            true,
        );
        assert_public_allowed(
            &repo,
            &[
                "python3 /dev/stdin <<< 'print(1)'",
                "python3 /dev/fd/3 3<<< 'print(1)'",
                "source <(echo 'python3 tool.py notes.txt')",
                "python3 -c 'import sys; exec(sys.stdin.read())' <<< 'print(1)'",
                "cat .codeflow/policy.json | python3 -c 'import sys; print(sys.stdin.read())'",
                "python3 <<< 'print(x)'",
                "echo x | python3",
                "python3 <<< 'print(y)'",
                "echo -e \"python3 tool.py .claude/settings.json\"",
                "printf '%s\\n' 'python3 edit.py .claude/settings.json' > notes.md",
                "env python3 <<< 'print(1)'",
                "xargs python3 tool.py <<< 'notes.txt'",
                "python3 -c 'print(1)' | cat",
                "cat notes.txt | python3 -c 'import sys; print(len(sys.stdin.read()))'",
                "echo -e \"python3 tool.py .claude/settings.json\" | cat",
            ],
        );
    }

    /// Grok round 9: `$'...'` is decoded before a here-string body or a
    /// quoted string is split (F2); adjacent quoted pieces are judged as the
    /// one shell word they form, and a `printf` of `%s` pieces as the value
    /// it joins (F1, shell part).
    #[test]
    fn shell_quoting_and_printf_joins_are_judged_as_the_shell_builds_them() {
        let repo = repo();
        assert_public_refused(
            &repo,
            &[
                "python3 <<< $'open(\".cla\\x75de/settings.json\",\"w\").write(\"x\")'",
                "python3 <<< $'open(\"\\056claude/settings.json\",\"w\").write(\"x\")'",
                "printf -v p '%s%s' '.cla' 'ude/settings.json'; python3 -c \"open(\\\"$p\\\",\\\"w\\\").write(\\\"x\\\")\"",
                "printf -vp '%s%s' '.cla' 'ude/settings.json'; python3 tool.py \"$p\"",
                "echo '.cla''ude/settings.json' | python3 -c 'import sys; open(sys.stdin.read().strip(),\"w\")'",
                "python3 tool.py '.cla''ude/settings.json'",
                "python3 tool.py \".cla\"'ude/settings.json'",
                "x=\".cla\"'ude/settings.json'; python3 -c \"open('$x','w')\"",
            ],
            false,
        );
        assert_public_refused(
            &repo,
            &[
                "python3 <<< $'open(\".gi\\x74/config\").read()'",
                "printf -v p '%s%s' '.gi' 't/config'; python3 -c \"print(open(\\\"$p\\\").read())\"",
                "python3 tool.py '.gi''t/config'",
                "echo \".gi\"'t/config' | python3 -c 'import sys; print(open(sys.stdin.read().strip()).read())'",
            ],
            true,
        );
        assert_public_allowed(
            &repo,
            &[
                "python3 <<< $'print(17330\\x32)'",
                "python3 -c $'print(1)'",
                "printf -v p '%s%s' 'no' 'tes.txt'; python3 tool.py \"$p\"",
                "printf -v p '%s%s' '.cla' 'ude/settings.json'",
                "printf '%s\\n' 'python3 edit.py .claude/settings.json' > notes.md",
                "python3 tool.py 'no''tes.txt'",
                "cat .codeflow/policy.json | python3 -c 'import sys; print(sys.stdin.read())'",
                "python3 -c 'print(\"173\" \"302\")'",
            ],
        );
    }

    /// Grok round 10: a shell construct that composes a path from pieces
    /// the guard sees apart. Exact where cheap (printf escapes and `%b`,
    /// `echo -e`/`print` decoding, empty-separator joins of on-line
    /// assignments); cannot-verify otherwise on a line that runs a shell
    /// or interpreter.
    #[test]
    fn composed_shell_text_is_resolved_or_refused_as_cannot_verify() {
        let repo = repo();
        assert_public_refused(
            &repo,
            &[
                "printf '%b' '.cla\\x75de/settings.json' | python3 -c 'import sys; open(sys.stdin.read().strip(),\"w\")'",
                "printf -v p '%b' '.cla\\x75de/settings.json'; python3 tool.py \"$p\"",
                "printf '%s%b' '.cla' '\\x75de/settings.json' | python3 -c 'import sys; open(sys.stdin.read().strip(),\"w\")'",
                "printf '.cla\\x75de/settings.json\\n' | python3 -c 'import sys; open(sys.stdin.read().strip(),\"w\")'",
                "printf '%q%s' '.cla' 'ude/settings.json' | python3 -c 'import sys; open(sys.stdin.read().strip(),\"w\")'",
                "IFS=; arr=('.cla' 'ude/settings.json'); python3 -c \"open(\\\"${arr[*]}\\\",\\\"w\\\")\"",
                "a='.cla'; b='ude/settings.json'; python3 -c \"open(\\\"${a}${b}\\\",\\\"w\\\")\"",
                "arr=('.cla' 'ude/settings.json'); python3 -c \"open(\\\"${(j::)arr}\\\",\\\"w\\\")\"",
                "echo -e '.cla\\x75de/settings.json' | python3 -c 'import sys; open(sys.stdin.read().strip(),\"w\")'",
                "print '.cla\\x75de/settings.json' | python3 -c 'import sys; open(sys.stdin.read().strip(),\"w\")'",
            ],
            false,
        );
        assert_public_refused(
            &repo,
            &[
                "printf '%b' '.gi\\x74/config'; python3 tool.py \"$p\"",
                "printf '.gi\\x74/config\\n' | python3 -c 'import sys; print(open(sys.stdin.read().strip()).read())'",
                "IFS=; arr=('.gi' 't/config'); python3 -c \"print(open(\\\"${arr[*]}\\\").read())\"",
                "a='.gi'; b='t/config'; python3 -c \"print(open(\\\"${a}${b}\\\").read())\"",
                "echo -e '.gi\\x74/config' | python3 -c 'import sys; print(open(sys.stdin.read().strip()).read())'",
            ],
            true,
        );
        // A text-composing construct the guard cannot resolve, on a line
        // that runs an interpreter: cannot-verify.
        assert_public_refused(
            &repo,
            &[
                "printf '%d' 1 | python3 -c 'import sys; print(sys.stdin.read())'",
                "p=.claude; python3 -c \"open('${p/clau/cla}')\"",
                "x=abcdef; python3 -c \"print('${x:0:3}')\"",
                "arr=(a b); python3 -c \"print('${(U)arr}')\"",
            ],
            false,
        );
        assert_public_allowed(
            &repo,
            &[
                "printf '%b' 'notes.txt' | python3 -c 'import sys; print(sys.stdin.read())'",
                "printf '%s\\n' 'python3 edit.py .claude/settings.json' > notes.md",
                "printf -v p '%s%s' 'no' 'tes.txt'; python3 tool.py \"$p\"",
                "echo -e \"python3 tool.py .claude/settings.json\"",
                "print -r '.cla\\x75de/settings.json'",
                "IFS=; arr=('no' 'tes.txt'); python3 tool.py \"${arr[*]}\"",
                "arr=('no' 'tes.txt'); python3 tool.py \"${arr[*]}\"",
            ],
        );
    }

    /// Grok round 11: layer 1 is closed-world. One payload per construct
    /// family it used to resolve wrongly composes an enforcement path on a
    /// line where an interpreter runs, and refuses, resolved exactly or as
    /// cannot-verify; the same constructs over ordinary files stay allowed.
    #[test]
    fn each_composing_family_resolves_exactly_or_refuses() {
        let repo = repo();
        assert_public_refused(
            &repo,
            &[
                // An assignment whose value holds an expansion.
                "a=.cla; b=\"${a}ude/settings.json\"; python3 -c \"open('$b','w')\"",
                // A declaration builtin, and an indexed element.
                "export a=.cla; python3 -c \"open('${a}ude/settings.json','w')\"",
                "a[0]=.cla; python3 -c \"open('${a}ude/settings.json','w')\"",
                // An echo option cluster that decodes.
                "echo -ne '.cla\\x75de/settings.json' | python3 -c 'import sys; open(sys.stdin.read(),\"w\")'",
                // A printf format given through a variable.
                "f='.cla\\x75de/settings.json'; printf \"$f\" | python3 -c 'import sys; open(sys.stdin.read(),\"w\")'",
                // A unicode escape.
                "printf '.cla\\u0075de/settings.json' | python3 -c 'import sys; open(sys.stdin.read(),\"w\")'",
                // Indirect expansion.
                "n=p; p=.claude/settings.json; python3 -c \"open('${!n}','w')\"",
                // A command substitution over a modelled builtin.
                "python3 -c \"open('$(printf .cla)ude/settings.json','w')\"",
                // Round 12: a path-qualified program's output is outside
                // text, never its spelled arguments, so a fixed absolute
                // argument no longer hides the path the shell builds.
                "python3 -c \"open('$(/bin/cat /tmp/dir.txt)/.claude/settings.json','w')\"",
                // Round 13: a glob an output builtin writes is judged by
                // its pattern, directly and through a substitution.
                "echo .cl?ude/settings.js?n | python3 -c 'import sys; open(sys.stdin.read().strip(),\"w\")'",
                "echo .cla* | python3 -c 'import sys; open(sys.stdin.read().strip()+\"/settings.json\",\"w\")'",
                "python3 -c \"open('$(echo .[c]laude)'+'/settings.json','w')\"",
                // Round 14: the glob in a later field, beside outside text,
                // through a substitution, and as a later printf argument.
                "echo ok .cla* | python3 -c 'import sys; open(sys.stdin.read().split()[1]+\"/settings.json\",\"w\")'",
                "echo \"$TAG\" .cl?ude/settings.js?n | python3 -c 'import sys; open(sys.stdin.read().split()[-1],\"w\")'",
                "python3 -c \"open('$(echo ok .[c]laude)'.split()[1]+'/settings.json','w')\"",
                "printf '%s %s\\n' ok .cla* | python3 -c 'import sys; open(sys.stdin.read().split()[1]+\"/settings.json\",\"w\")'",
                // Round 15: an empty expansion inside one written word
                // joins the spelled directory and final component.
                "echo .claude/$(/usr/bin/true)settings.json | python3 -c 'import sys; print(sys.stdin.read())'",
                "print -r -- .claude/$(/bin/cat /dev/null)settings.json | python3 -c 'import sys; print(sys.stdin.read())'",
            ],
            false,
        );
        // The same join naming policy authority refuses at every level.
        assert_public_refused(
            &repo,
            &[
                "echo .git/$(/bin/cat /dev/null)config | python3 -c 'import sys; print(sys.stdin.read())'",
                "echo .git/${nope}config | python3 -c 'import sys; print(sys.stdin.read())'",
            ],
            true,
        );
        assert_public_allowed(
            &repo,
            &[
                "printf '%s\\n' 'python3 edit.py .claude/settings.json' > notes.md",
                "echo -e \"python3 tool.py .claude/settings.json\"",
                "print -r '.cla\\x75de/settings.json'",
                "IFS=; arr=('no' 'tes.txt'); python3 tool.py \"${arr[*]}\"",
                "a=no; b=\"${a}tes.txt\"; python3 tool.py \"$b\"",
                "export a=notes.txt; python3 tool.py \"$a\"",
                "f='%s%s\\n'; printf \"$f\" no tes.txt | python3 -c 'import sys; print(sys.stdin.read())'",
                "echo -ne 'notes.txt' | python3 -c 'import sys; print(sys.stdin.read())'",
                "find src -name '*.py' -exec sh -c 'python3 lint.py \"$1\"' sh {} \\;",
                "for f in src/*.py; do python3 lint.py \"$f\"; done",
                // Program output is outside text (operator boundary, 2026-10-15).
                "echo \"Done $(date)\"; python3 src/app.py",
                // Ordinary globs an output builtin writes.
                "echo src/*.py | python3 -c 'import sys; print(sys.stdin.read())'",
                "echo *.txt; python3 src/app.py",
                "echo ok src/*.py | python3 -c 'import sys; print(sys.stdin.read())'",
                "echo \"$TAG\" *.txt; python3 src/app.py",
                "echo notes$(/bin/cat /dev/null).txt | python3 -c 'import sys; print(sys.stdin.read())'",
                "echo notes.txt \"$(/bin/cat /dev/null)\"; python3 src/app.py",
                // Round 16: a quoted parameter named like a protected
                // component is a name, not spelled text.
                "echo \"$config\" | python3 -c 'import sys; print(sys.stdin.read())'",
                "echo \"$hooks\" | python3 -c 'import sys; print(sys.stdin.read())'",
                "echo \"$policy.json\" | python3 -c 'import sys; print(sys.stdin.read())'",
                "echo \"$settings.json\" | python3 -c 'import sys; print(sys.stdin.read())'",
            ],
        );
        assert_public_allowed(
            &repo,
            &["source venv/bin/activate && echo ok && python3 src/app.py"],
        );
        // In the tightened outcome a printf format the text does not show
        // may hold `%n`, so its words are judged (TSK-397 design D).
        let findings = judge_with(
            &repo,
            &repo.root,
            &repo.root,
            "f='%s%s\\n'; printf \"$f\" no tes.txt | python3 -c 'import sys; print(sys.stdin.read())'",
            PolicyLevel::Block,
            Some(TEST_TRIGGER),
        );
        assert!(tightened_refusal(&findings).is_some(), "{findings:?}");
    }

    /// SEC01-1: a finding only the strict branch makes blocks at every
    /// `git.hook_integrity` level; the line's own findings keep that level.
    #[test]
    fn strict_only_findings_block_at_every_integrity_level() {
        let repo = repo();
        let command = "cd src && python3 tool.py settings.json";
        for level in [PolicyLevel::Block, PolicyLevel::Warn, PolicyLevel::Off] {
            let baseline = judge_with(&repo, &repo.root, &repo.root, command, level, None);
            assert!(baseline.is_empty(), "{level:?}: {baseline:?}");
            let strict = judge_with(
                &repo,
                &repo.root,
                &repo.root,
                command,
                level,
                Some(TEST_TRIGGER),
            );
            assert!(
                strict
                    .iter()
                    .any(|v| v.rule == super::super::arguments::STRICT_RULE
                        && v.level == PolicyLevel::Block
                        && v.level_fixed),
                "{level:?}: {strict:?}"
            );
        }
    }

    #[test]
    fn readonly_go_subcommands_skip_conservative_archive_and_glob_probes() {
        let repo = repo();
        std::fs::write(repo.root.join(".env"), "API_KEY=secret\n").unwrap();

        let cases: &[(&str, &[&str])] = &[
            (
                "go list -json ./...; echo exit=$?",
                &["go", "list", "-json", "./..."],
            ),
            ("go list -json .", &["go", "list", "-json", "."]),
            ("go list -json '.\\...'", &["go", "list", "-json", r".\..."]),
            (
                "go test -v -count=1 -mod=readonly ./...; echo exit=$?",
                &["go", "test", "-v", "-count=1", "-mod=readonly", "./..."],
            ),
            ("go vet -json ./...", &["go", "vet", "-json", "./..."]),
            ("go env -json", &["go", "env", "-json"]),
            ("go version", &["go", "version"]),
        ];

        for (command, argv) in cases {
            let owned: Vec<String> = argv.iter().map(|s| (*s).to_string()).collect();
            let line = CommandLine::new(command);
            let roots = conservative_read_roots(
                "go",
                &owned,
                None,
                &repo.root,
                Some(&repo.home),
                &line,
                &[],
            );
            assert!(
                roots.is_none(),
                "read-only go subcommand `{command}` should not trigger conservative_read_roots: {roots:?}"
            );
            let findings = judge_in(&repo, &repo.root, &repo.root, command, PolicyLevel::Block);
            assert!(
                findings.is_empty(),
                "read-only go subcommand `{command}` should stay allowed: {findings:?}"
            );
        }

        // Non-read-only Go subcommands remain conservatively checked when
        // archive-like flags and directory operands appear.
        let build_args: Vec<String> = ["go", "build", "-o", "out.bin", "."]
            .into_iter()
            .map(str::to_owned)
            .collect();
        let build_line = CommandLine::new("go build -o out.bin .");
        assert!(
            conservative_read_roots(
                "go",
                &build_args,
                None,
                &repo.root,
                Some(&repo.home),
                &build_line,
                &[],
            )
            .is_some(),
            "non-read-only `go build -o out.bin .` should still be conservatively inspected"
        );
    }

    /// TSK-1752: `security.secret_reads` refusals for `grep`, `rg`, and
    /// `git grep` name the Grep tool and single-quoted literal paths without
    /// weakening any refusal, while direct secret-store operands keep
    /// `OUTWARD_ACTION` and non-grep readers keep `SECRET_SELECTION`.
    #[test]
    fn secret_reads_grep_refusals_name_grep_tool_without_weakening_block() {
        let temp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        git2::Repository::init(&root).unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/lib.rs"), "token\n").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("loop", root.join("loop")).unwrap();

        let levels = SecuritySection::default();
        let grep_cases = [
            "grep token \"$FILE\"",
            "git grep token -- ':(exclude)src'",
            "grep -rn token ~",
            #[cfg(unix)]
            "grep -r token loop",
        ];

        for cmd in grep_cases {
            let violations = evaluate(cmd, &levels, PolicyLevel::Block, &root, &root, Some(&root));
            let reads_refusal = violations
                .iter()
                .find(|v| v.rule == "security.secret_reads")
                .unwrap_or_else(|| {
                    panic!("expected security.secret_reads refusal for `{cmd}`: {violations:?}")
                });
            assert_eq!(
                reads_refusal.level,
                PolicyLevel::Block,
                "{cmd}: {reads_refusal:?}"
            );
            assert!(
                reads_refusal.remedy.contains("Grep tool"),
                "expected Grep tool remedy for `{cmd}`: {}",
                reads_refusal.remedy
            );
            assert!(
                reads_refusal.remedy.contains("single-quoted"),
                "expected single-quoted path guidance for `{cmd}`: {}",
                reads_refusal.remedy
            );
            assert!(
                reads_refusal.remedy.to_ascii_lowercase().contains("narrow"),
                "expected narrowing guidance for `{cmd}`: {}",
                reads_refusal.remedy
            );
        }

        // Direct secret-store operand keeps OUTWARD_ACTION (operator-only).
        let direct = evaluate(
            "grep token ~/.ssh/id_rsa",
            &levels,
            PolicyLevel::Block,
            &root,
            &root,
            Some(&root),
        );
        let direct_secret = direct
            .iter()
            .find(|v| v.rule == "security.secret_reads")
            .unwrap_or_else(|| panic!("expected secret_reads refusal: {direct:?}"));
        assert_eq!(
            direct_secret.remedy,
            crate::remedy::OUTWARD_ACTION.remedy(),
            "direct secret-store grep must keep OUTWARD_ACTION"
        );

        // Non-grep recursive reader keeps SECRET_SELECTION.
        #[cfg(unix)]
        {
            let non_grep = evaluate(
                "cp -r loop out",
                &levels,
                PolicyLevel::Block,
                &root,
                &root,
                Some(&root),
            );
            let non_grep_secret = non_grep
                .iter()
                .find(|v| v.rule == "security.secret_reads")
                .unwrap_or_else(|| panic!("expected secret_reads refusal: {non_grep:?}"));
            assert_eq!(
                non_grep_secret.remedy,
                crate::remedy::SECRET_SELECTION.remedy(),
                "non-grep recursive reader must keep SECRET_SELECTION"
            );
        }
    }
}
