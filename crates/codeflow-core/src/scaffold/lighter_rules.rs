//! The rules of form in an existing project (ADR-0020, note of 2026-12-24).
//!
//! These rules refused until 4.3.0 and warn by default since. `codeflow
//! update` moves none of them by itself, because it cannot tell a `block` a
//! project chose from the one an earlier release wrote. It names them
//! (`notes`), and `codeflow update --lighter-rules` moves them ([`lighten`])
//! when somebody asks for it.

use std::path::Path;

use serde_json::Value;

use super::state::{read_beneath_root, write_record_if_unchanged, ProjectState};
use super::version::check_write_version;
use super::{json_edit, Report, ScaffoldError, Shown};
use crate::hooks::{LIGHTER_RULES_COMMAND, RULES_OF_FORM};
use crate::shown;

const POLICY: &str = ".codeflow/policy.json";

type Rule = (&'static str, &'static str);

/// The rules of form `policy` sets to `block`.
fn refusing(policy: &Value) -> Vec<Rule> {
    rules_where(policy, |level| {
        level.and_then(Value::as_str) == Some("block")
    })
}

/// The rules of form `policy` has no key for: they follow the default.
fn unset(policy: &Value) -> Vec<Rule> {
    rules_where(policy, |level| level.is_none())
}

fn rules_where(policy: &Value, holds: impl Fn(Option<&Value>) -> bool) -> Vec<Rule> {
    RULES_OF_FORM
        .iter()
        .copied()
        .filter(|(key, _)| holds(policy.pointer(&format!("/git/{key}"))))
        .collect()
}

/// The rule of form that only warns at every level since 4.4.0
/// (`GitPolicy::pr_one_task_level`): no standing note names it, and the
/// update that crosses to 4.4.0 says so once (`pr_one_task_note`).
const ONLY_WARNS: &str = "pr_one_task";

/// The first release in which `git.pr_one_task = "block"` only warns.
const PR_ONE_TASK_WARNS_SINCE: &str = "4.4.0";

/// The line the update from a release before 4.4.0 gives a project whose
/// `policy` sets `git.pr_one_task` to `block`; `None` otherwise.
/// `from_version` is the version the project state held when the run
/// started. It moves only when the run saves the state, so a run cut off
/// before that gives the line again, and every later run gives none.
fn pr_one_task_note(policy: &Value, from_version: &str) -> Option<Shown> {
    let crosses = super::version::is_older(from_version, PR_ONE_TASK_WARNS_SINCE) == Ok(true);
    let blocks = refusing(policy).iter().any(|(key, _)| *key == ONLY_WARNS);
    (crosses && blocks).then(|| {
        shown!(
            "git.pr_one_task = \"block\" in {} only warns since 4.4.0, and a pull request whose class cannot be worked out is judged as code, the strictest class",
            Shown::path(POLICY)
        )
    })
}

/// What `codeflow update` says about the rules of form, from the policy file
/// as the run leaves it, for a run that started at `from_version`. Nothing
/// for a project whose policy file is absent or does not read: the sync of
/// that file reports it.
pub(super) fn notes(root: &Path, from_version: &str) -> Vec<Shown> {
    let Some(policy) = read_beneath_root(root, POLICY)
        .ok()
        .flatten()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
    else {
        return Vec::new();
    };
    let mut notes: Vec<Shown> = pr_one_task_note(&policy, from_version)
        .into_iter()
        .collect();
    let named = |rules: &[Rule]| {
        let names = rules
            .iter()
            .map(|(key, name)| shown!("git.{} ({})", Shown::fixed(key), Shown::fixed(name)));
        Shown::join(names, ", ")
    };
    let mut refusing = refusing(&policy);
    refusing.retain(|(key, _)| *key != ONLY_WARNS);
    if !refusing.is_empty() {
        notes.push(shown!(
            "rules of form that refuse here and could only warn: {}. This update leaves them at \"block\"; to let all of them warn, run `{}`",
            named(&refusing),
            Shown::fixed(LIGHTER_RULES_COMMAND)
        ));
    }
    let mut unset = unset(&policy);
    unset.retain(|(key, _)| *key != ONLY_WARNS);
    if !unset.is_empty() {
        let lines = unset
            .iter()
            .map(|(key, _)| shown!("\"{}\": \"block\"", Shown::fixed(key)));
        notes.push(shown!(
            "rules of form your policy file has no key for, which only warn since 4.3.0: {}. To refuse one, add its line under \"git\" in {}: {}. Add commit_length only when every binary you run and pin is 4.3.0 or later",
            named(&unset),
            Shown::path(POLICY),
            Shown::join(lines, ", ")
        ));
    }
    notes
}

/// `codeflow update --lighter-rules`: move every rule of form the policy file
/// sets to `block` to `warn`, and nothing else. The file is replaced as a
/// whole in one step, so a run that is cut off leaves the old file or the
/// new one. An edit somebody saves while the command runs is kept, within
/// the limits that `write_record_if_unchanged` names.
///
/// # Errors
///
/// [`ScaffoldError::NotInitialized`] outside a project, a refusal for a
/// binary older than the project's pin, and an error that changes nothing
/// when the policy file does not read, is behind a symlink, cannot be
/// edited without touching another byte, or was saved by somebody else
/// while the command ran.
pub fn lighten(root: &Path, binary_version: &str) -> Result<Report, ScaffoldError> {
    let state = ProjectState::load(root)?;
    check_write_version(&state.scaffold_version, binary_version, "update")?;
    let mut report = Report::new(Shown::fixed(LIGHTER_RULES_COMMAND));
    let Some(text) = read_beneath_root(root, POLICY)? else {
        report.notes.push(shown!(
            "nothing to move: there is no {}, so every rule of form warns",
            Shown::path(POLICY)
        ));
        return Ok(report);
    };
    let mut policy: Value = serde_json::from_str(&text)?;
    let mut rules = refusing(&policy);
    if rules.iter().any(|(key, _)| *key == "commit_body") && lowers_footers(&policy) {
        rules.retain(|(key, _)| *key != "commit_body");
        report.notes.push(shown!(
            "left git.commit_body at \"block\": at \"warn\" a commit without a footer that git.commit_required_footers names would only warn; set git.commit_format to \"block\" to keep that refusal, then run `{}` again",
            Shown::fixed(LIGHTER_RULES_COMMAND)
        ));
    }
    if rules.is_empty() {
        report.notes.push(shown!(
            "nothing to move: no rule of form is at \"block\" in {}",
            Shown::path(POLICY)
        ));
        return Ok(report);
    }
    let mut edited = text.clone();
    for (key, _) in &rules {
        policy["git"][key] = Value::from("warn");
        edited = json_edit::replace_value(&edited, &["git", key], "\"warn\"")
            .ok_or_else(|| edit_error(&rules))?;
    }
    let edited = json_edit::verified(edited, &policy).ok_or_else(|| edit_error(&rules))?;
    write_record_if_unchanged(
        root,
        POLICY,
        &text,
        edited.as_bytes(),
        LIGHTER_RULES_COMMAND,
    )?;
    let moved = rules
        .iter()
        .map(|(key, name)| {
            shown!(
                "moved git.{} to \"warn\" ({}). To refuse again, set it to \"block\"; `codeflow update` keeps it",
                Shown::fixed(key),
                Shown::fixed(name)
            )
        })
        .collect();
    report.file_with_notes(POLICY, super::report::Action::Changed, moved);
    report.notes.push(shown!(
        "commit {} and land it: `codeflow ci` judges a pull request by the policy of its target branch, and the hooks judge by the policy of the default branch",
        Shown::path(POLICY)
    ));
    Ok(report)
}

/// Whether moving `commit_body` to `warn` would lower the level of a missing
/// required footer, which follows `commit_body` (`GitPolicy::commit_footer_level`).
/// A policy the hooks cannot read counts as lowering, so nothing is moved
/// that cannot be judged.
fn lowers_footers(policy: &Value) -> bool {
    let required = policy
        .pointer("/git/commit_required_footers")
        .and_then(Value::as_array)
        .is_some_and(|footers| !footers.is_empty());
    if !required {
        return false;
    }
    let level = |value: &Value| {
        crate::hooks::Policy::parse(&value.to_string())
            .ok()
            .map(|parsed| parsed.git.commit_footer_level())
    };
    let mut lighter = policy.clone();
    lighter["git"]["commit_body"] = Value::from("warn");
    match (level(policy), level(&lighter)) {
        (Some(before), Some(after)) => before != after,
        _ => true,
    }
}

fn edit_error(rules: &[Rule]) -> ScaffoldError {
    let keys = rules
        .iter()
        .map(|(key, _)| shown!("git.{}", Shown::fixed(key)));
    ScaffoldError::invalid(
        Shown::path(POLICY),
        shown!(
            "cannot move {} without touching other text, so nothing was changed; look for a key that stands twice, or set them to \"warn\" by hand",
            Shown::join(keys, ", ")
        ),
    )
}
