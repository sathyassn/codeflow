//! Resolve the range and branch context before any range rule runs.
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use codeflow_core::hooks::repo;
use codeflow_core::workgraph::{
    declared_work_target_at_revision, default_work_target, default_work_target_ref, history,
    planning_branch_target_at_revision, PlanningBranchTarget,
};

use super::{
    base_refs, detect_range, detect_target, named_branch, resolve_base, rev_parse, CiArgs,
};

pub(super) struct Context {
    pub head: String,
    pub base: Option<String>,
    pub base_candidates: Vec<String>,
    pub named_base: Option<String>,
    pub range_source: String,
    pub branch: String,
    pub into: Option<String>,
    pub target: String,
}

pub(super) fn resolve(
    root: &Path,
    args: &CiArgs,
    environment: &BTreeMap<String, String>,
    protected: &[String],
) -> Result<Context, String> {
    let env = |key: &str| environment.get(key).cloned().filter(|v| !v.is_empty());
    let detected = detect_range(env, protected);
    let (head, branch) = head_context(root, args, environment, &detected)?;
    let explicit_target = args
        .into
        .clone()
        .map(|name| (name, "--into"))
        .or_else(|| detect_target(env).map(|name| (name, "CI target metadata")));
    let fallback = matches!(detected.source, super::RangeSource::ProtectedBranches);
    let base_falls_back = fallback && args.base.is_none();
    // Eligibility is decided once: a declared target that may not select the
    // base selects no acceptance target either.
    let declared = if explicit_target.is_none() {
        eligible_declared(root, &branch, &head, protected, base_falls_back)?
    } else {
        None
    };
    let mut range_source = detected.source.to_string();
    let mut base_candidates = detected.base_candidates;
    if let Some(base) = &args.base {
        base_candidates = vec![base.clone()];
        range_source = "explicit --base flag".into();
    } else if fallback {
        if let Some((tip, source)) = target_tip(
            root,
            explicit_target.as_ref(),
            declared.as_ref(),
            &branch,
            &head,
            &base_candidates,
        )? {
            base_candidates = vec![tip];
            range_source = source;
        }
    }
    let named_base = args.base.as_deref().and_then(named_branch);
    note_base_disagreement(declared.as_deref(), named_base.as_deref());
    let commit_base = base_candidates
        .first()
        .is_some_and(|base| named_branch(base).is_none());
    let base = resolve_base(root, &base_candidates).map_err(|error| base_refusal(&error))?;
    // Pin every downstream reader to the same object, even if a ref moves.
    if let Some(base) = &base {
        base_candidates = vec![base.clone()];
    }
    let tracked = tracked_range(root, base.as_deref(), &head)?;
    if branch.is_empty() && tracked {
        return Err("detached checkout has no branch context; pass --branch <name> for this head before acceptance can be judged".into());
    }
    // A body-less push with no changed commits has no acceptance or PR-body
    // decision that depends on a target. Several refs may share its tip.
    let has_body =
        args.pr_body.is_some() || args.pr_body_file.is_some() || env("CODEFLOW_PR_BODY").is_some();
    let empty_push = base.as_deref() == Some(head.as_str()) && !has_body;
    let (into, source) = if let Some((name, source)) = explicit_target {
        (Some(normalize(&name)), source)
    } else if let Some(target) = declared {
        (Some(normalize(&target)), "branch declared target")
    } else if let Some(name) = &named_base {
        (Some(name.clone()), "named --base")
    } else if empty_push {
        (None, "range without an acceptance target")
    } else {
        let inferred = base
            .as_deref()
            .map(|base| {
                target_at_commit(
                    root,
                    base,
                    &branch,
                    protected,
                    commit_base && (tracked || has_body),
                )
            })
            .transpose()?
            .flatten();
        (inferred, "branches at the resolved base commit")
    };
    let target = super::line_target(root, into.as_deref())?;
    print_target(&target, into.is_some().then_some(source));
    Ok(Context {
        head,
        base,
        base_candidates,
        named_base,
        range_source,
        branch,
        into,
        target,
    })
}

/// Print the acceptance target and where it came from (`None`: the
/// repository default). The pre-push hook hands over the destination's
/// default branch as `--into`, and the destination names that branch, so
/// the target is shown escaped (TSK-388).
fn print_target(target: &str, source: Option<&str>) {
    let shown = codeflow_core::git::display_text(target);
    match source {
        Some(source) => println!("codeflow ci: acceptance target '{shown}' ({source})"),
        None => println!("codeflow ci: target '{shown}' (repository default)"),
    }
}

fn note_base_disagreement(declared: Option<&str>, named_base: Option<&str>) {
    if let (Some(target), Some(base)) = (declared, named_base) {
        if normalize(target) != base {
            let notice = codeflow_core::remedy::Finding::new(
                format!("declared target '{target}' differs from named --base '{base}'; the base selects the range and the declared target selects acceptance binding"),
                codeflow_core::remedy::CI_BASE_TARGET_DIFFER.remedy(),
            );
            println!("{}", notice.line("codeflow ci", "note"));
        }
    }
}

/// A branch's declared target, judged once for every caller.
pub(in crate::cmd) enum Declared {
    /// It may select the base and the acceptance target.
    Eligible(String),
    /// It selects neither, for the reason given.
    Rejected { target: String, reason: String },
}

/// Judge a branch's declared target the same way for `codeflow ci` and the
/// pre-push hook. A protected branch counts. An epic line counts only when
/// trusted records bind it to the branch's epic or a standalone task's
/// declared target: those on the protected branch, or those at the line's
/// own remote-tracking ref. Both are read when they exist, and a refusal
/// or an unreadable record at either wins over a binding at the other
/// (TSK-1286). A local branch
/// never binds anything, because the change's author can create one at any
/// commit; the remote is trusted only as far as the host protects
/// `integration/*` and every name in `protected_branches`.
pub(in crate::cmd) fn judged_declared_target(
    root: &Path,
    branch: &str,
    head: &str,
    protected: &[String],
) -> Result<Option<Declared>, String> {
    use codeflow_core::workgraph::{epic_line_binding, EpicLineBinding};
    let Some(target) = declared_target(root, branch, head)? else {
        return Ok(None);
    };
    let name = normalize(&target);
    let policy = super::GitPolicy {
        protected_branches: protected.to_vec(),
        ..Default::default()
    };
    let shape = name != normalize(branch) && codeflow_core::workgraph::is_stable_work_target(&name);
    if shape && policy.branch_is_protected(&name) {
        return Ok(Some(Declared::Eligible(target)));
    }
    if !shape || codeflow_core::workgraph::line_adoption::epic_id(&name).is_err() {
        let reason = format!(
            "is not a protected branch or a valid epic line distinct from '{}'",
            codeflow_core::git::display_text(branch)
        );
        return Ok(Some(Declared::Rejected { target, reason }));
    }
    let bind = |anchor: &str, place: &str| {
        epic_line_binding(root, branch, head, &name, anchor, place).map_err(|e| e.to_string())
    };
    let tips = detect_range(|_: &str| None, protected).base_candidates;
    let first = match resolve_base(root, &tips).map_err(|error| base_refusal(&error))? {
        Some(anchor) => bind(&anchor, "the protected branch")?,
        None => EpicLineBinding::Unbound("has no protected branch to read records from".into()),
    };
    if let EpicLineBinding::Refused(reason) = &first {
        let reason = format!("{reason}, so it is not a bound epic line");
        return Ok(Some(Declared::Rejected { target, reason }));
    }
    // Every applicable anchor is read before a binding is accepted: the
    // line's tip is read even when the protected branch binds, and a
    // refusal or an unreadable record there wins (TSK-1286).
    let remote = format!("origin/{name}");
    let second = match rev_parse(root, &format!("refs/remotes/{remote}"))? {
        None => None,
        Some(tip) => Some(bind(&tip, &format!("'{remote}'"))?),
    };
    if let Some(EpicLineBinding::Refused(reason)) = &second {
        let reason = format!("{reason}, so it is not a bound epic line");
        return Ok(Some(Declared::Rejected { target, reason }));
    }
    let reason = match (first, second) {
        (EpicLineBinding::Bound, _) | (_, Some(EpicLineBinding::Bound)) => {
            return Ok(Some(Declared::Eligible(target)));
        }
        (EpicLineBinding::Unbound(unbound), None) => {
            format!("{unbound}, and '{remote}' does not exist (a local-only line never counts)")
        }
        (_, Some(EpicLineBinding::Unbound(reason) | EpicLineBinding::Refused(reason)))
        | (EpicLineBinding::Refused(reason), None) => reason,
    };
    let reason = format!("{reason}, so it is not a bound epic line");
    Ok(Some(Declared::Rejected { target, reason }))
}

/// The eligible declared target, warning once when one is rejected.
fn eligible_declared(
    root: &Path,
    branch: &str,
    head: &str,
    protected: &[String],
    base_falls_back: bool,
) -> Result<Option<String>, String> {
    let (target, reason) = match judged_declared_target(root, branch, head, protected)? {
        None => return Ok(None),
        Some(Declared::Eligible(target)) => return Ok(Some(target)),
        Some(Declared::Rejected { target, reason }) => (target, reason),
    };
    let effect = if base_falls_back {
        "base falls back to the policy protected branches and the acceptance target is chosen without it"
    } else {
        "the acceptance target is chosen without it"
    };
    let warning = codeflow_core::remedy::Finding::new(
        format!("branch declared target '{target}' {reason}; {effect}"),
        codeflow_core::remedy::CI_BASE_UNRESOLVED.remedy(),
    );
    println!("{}", warning.line("codeflow ci", "warning"));
    Ok(None)
}

/// The tip of a target that bounds a bare run's range. A declared target
/// resolves only through its remote-tracking ref: a local branch of that
/// name is never the base, and one that differs is named.
/// On the protected-branch fallback: the tip of the explicit or declared
/// target and the range source that names it, or `None` to keep the
/// detected base.
fn target_tip(
    root: &Path,
    explicit_target: Option<&(String, &'static str)>,
    declared: Option<&String>,
    branch: &str,
    head: &str,
    base_candidates: &[String],
) -> Result<Option<(String, String)>, String> {
    let Some((target, source)) = explicit_target
        .map(|(name, source)| (name, *source))
        .or_else(|| declared.map(|name| (name, "branch declared target")))
    else {
        return Ok(None);
    };
    let tip = local_base(
        root,
        target,
        source,
        branch,
        head,
        explicit_target.is_some(),
    )?;
    // A declared target that the default branch has long passed
    // would compare the head with every commit since the target
    // forked; the default branch is the base instead (Platform,
    // 2026-12-28: one commit judged against 3,671).
    let tip = match tip {
        Some(tip)
            if explicit_target.is_none() && far_behind(root, &tip, head, base_candidates)? =>
        {
            warn_far_behind(root, target, branch, head, base_candidates);
            None
        }
        tip => tip,
    };
    Ok(tip.map(|tip| {
        let source = format!(
            "{source} '{}' for branch '{}'",
            codeflow_core::git::display_text(target),
            codeflow_core::git::display_text(branch)
        );
        (tip, source)
    }))
}

fn local_base(
    root: &Path,
    target: &str,
    source: &str,
    branch: &str,
    head: &str,
    explicit: bool,
) -> Result<Option<String>, String> {
    let name = normalize(target);
    let candidates = if explicit {
        target_candidates(target)
    } else {
        vec![format!("refs/remotes/origin/{name}")]
    };
    let local = if explicit {
        None
    } else {
        rev_parse(root, &format!("refs/heads/{name}"))?
    };
    if let Some(tip) = resolve_base(root, &candidates)? {
        if local.as_ref().is_some_and(|local| *local != tip) {
            let notice = codeflow_core::remedy::Finding::new(
                format!("local branch '{name}' differs from 'origin/{name}'; the remote-tracking ref is used"),
                codeflow_core::remedy::CI_BASE_UNRESOLVED.remedy(),
            );
            println!("{}", notice.line("codeflow ci", "note"));
        }
        if !explicit {
            check_declared_base(root, target, branch, &tip, head)?;
        }
        return Ok(Some(tip));
    }
    let reason = if local.is_some() {
        "exists only as a local branch, which cannot supply a declared base".to_string()
    } else if explicit {
        "does not resolve".to_string()
    } else {
        format!(
            "does not resolve: the target of this record no longer exists; correct integration_target in {}",
            record_name(root, branch, head)
        )
    };
    let warning = codeflow_core::remedy::Finding::new(
        format!("{source} '{target}' {reason}; base falls back to the policy protected branches"),
        codeflow_core::remedy::CI_BASE_UNRESOLVED.remedy(),
    );
    println!("{}", warning.line("codeflow ci", "warning"));
    Ok(None)
}

/// Whether the declared target's tip `tip` is far behind the default branch
/// for `head`: the head's merge-base with the default branch (the first of
/// `defaults` that resolves) is newer than, a descendant of, its merge-base
/// with the target. Every commit the head adds over the default branch is
/// then also counted against the target, together with every commit the
/// default branch gained since the target forked. Only a target whose every
/// commit the default branch already holds is far behind: a line with
/// commits of its own is still in use, and what it never received has to be
/// checked. Cheap history reads decide it, before any range is compared.
fn far_behind(root: &Path, tip: &str, head: &str, defaults: &[String]) -> Result<bool, String> {
    let Some(default_tip) = resolve_base(root, defaults)? else {
        return Ok(false);
    };
    let repository = repo::open(root)?.ok_or("repository is absent")?;
    let commit = |revision: &str| {
        repository
            .revparse_single(revision)
            .and_then(|object| object.peel_to_commit())
            .map(|commit| commit.id())
            .map_err(|error| error.to_string())
    };
    let (tip, head, default_tip) = (commit(tip)?, commit(head)?, commit(&default_tip)?);
    if tip == default_tip {
        return Ok(false);
    }
    let merge_base = |one, other| {
        history::merge_base_opt(&repository, one, other).map_err(|error| error.to_string())
    };
    if merge_base(default_tip, tip)? != Some(tip) {
        return Ok(false);
    }
    let (Some(to_default), Some(to_target)) =
        (merge_base(head, default_tip)?, merge_base(head, tip)?)
    else {
        return Ok(false);
    };
    Ok(to_default != to_target
        && history::descendant_of(&repository, to_default, to_target)
            .map_err(|error| error.to_string())?)
}

/// Say at once that the declared target is far behind the default branch,
/// which becomes the base; the run goes on and is not refused for it.
fn warn_far_behind(root: &Path, target: &str, branch: &str, head: &str, defaults: &[String]) {
    let default = defaults
        .first()
        .map_or_else(|| "the default branch".to_string(), |name| normalize(name));
    let warning = codeflow_core::remedy::Finding::new(
        format!(
            "branch declared target '{}': the target of this record is far behind {}; correct integration_target in {}; the base is {} instead, so the target's own history is not compared",
            codeflow_core::git::display_text(target),
            codeflow_core::git::display_text(&default),
            record_name(root, branch, head),
            codeflow_core::git::display_text(&default),
        ),
        codeflow_core::remedy::CI_BASE_UNRESOLVED.remedy(),
    );
    println!("{}", warning.line("codeflow ci", "warning"));
}

/// The id of the task record the branch claims at `head`, for a message
/// that asks to correct it.
fn record_name(root: &Path, branch: &str, head: &str) -> String {
    match codeflow_core::workgraph::declared_work_record_id_at_revision(root, branch, head) {
        Ok(Some(id)) => id,
        _ => format!(
            "the task record of branch '{}'",
            codeflow_core::git::display_text(branch)
        ),
    }
}

fn head_context(
    root: &Path,
    args: &CiArgs,
    environment: &BTreeMap<String, String>,
    detected: &super::DetectedRange,
) -> Result<(String, String), String> {
    let head_ref = args.head.as_deref().unwrap_or(&detected.head);
    let head = rev_parse(root, head_ref)?.ok_or_else(|| {
        format!(
            "head '{}' does not name a commit; nothing was verified",
            codeflow_core::git::display_text(head_ref)
        )
    })?;
    let head_source = if args.head.is_some() {
        "--head"
    } else {
        detected.head_source
    };
    let (branch, branch_source) = branch(root, args, environment)?;
    // A branch name can hold any character git accepts (TSK-388).
    let shown = if branch.is_empty() {
        "none".to_string()
    } else {
        codeflow_core::git::display_text(&branch)
    };
    println!(
        "codeflow ci: head {head} ({head_source}: {}); branch context '{shown}' ({branch_source})",
        codeflow_core::git::display_text(head_ref)
    );
    if args.head.is_some() && args.branch.is_none() {
        println!("codeflow ci: context: pass --branch <name> if this head belongs to another line; branch context selects frozen or amendable acceptance binding");
    }
    Ok((head, branch))
}

fn base_refusal(error: &str) -> String {
    codeflow_core::remedy::Finding::new(
        format!(
            "cannot resolve the base because git refused it: {}",
            error.replace('\n', "\n  ")
        ),
        codeflow_core::remedy::CI_BASE_REFUSED.remedy(),
    )
    .to_string()
}

fn branch(
    root: &Path,
    args: &CiArgs,
    environment: &BTreeMap<String, String>,
) -> Result<(String, String), String> {
    if let Some(name) = &args.branch {
        return Ok((name.clone(), "--branch".into()));
    }
    if let Some((name, source)) =
        super::detect_branch(|key| environment.get(key).cloned().filter(|v| !v.is_empty()))
    {
        return Ok((name, source.into()));
    }
    let name = repo::open(root)?
        .map(|repo| repo::current_branch(&repo))
        .transpose()?
        .unwrap_or_default();
    let source = if name.is_empty() {
        "detached checkout"
    } else {
        "checkout HEAD"
    };
    Ok((name, source.into()))
}

pub(super) fn normalize(name: &str) -> String {
    named_branch(name).unwrap_or_else(|| name.to_string())
}

fn target_candidates(target: &str) -> Vec<String> {
    base_refs(target)
}

fn declared_target(root: &Path, branch: &str, head: &str) -> Result<Option<String>, String> {
    if let Some(target) =
        declared_work_target_at_revision(root, branch, head).map_err(|e| e.to_string())?
    {
        return Ok(Some(target));
    }
    if branch.starts_with("integration/") {
        return default_work_target(root).map_err(|e| e.to_string());
    }
    let Some(suffix) = branch.strip_prefix("plan/") else {
        return Ok(None);
    };
    let candidate = format!("integration/{suffix}");
    let Ok(epic) = codeflow_core::workgraph::line_adoption::epic_id(&candidate) else {
        return Ok(None);
    };
    let line_entries: Vec<(String, String)> = branches(root)?
        .into_iter()
        .filter(|(name, _)| {
            codeflow_core::workgraph::line_adoption::epic_id(name).is_ok_and(|id| id == epic)
        })
        .collect();
    let names: BTreeSet<String> = line_entries.iter().map(|(name, _)| name.clone()).collect();
    if !names.is_empty() {
        if let Some(resolved) =
            resolve_planning_target_against_lines(root, branch, head, &line_entries, &names)?
        {
            return Ok(Some(resolved));
        }
    }
    match names.len() {
        0 => Ok(None),
        1 => Ok(names.into_iter().next()),
        _ => Err(format!("planning branch '{}' has several epic lines: {}; pass --into <target> and --base <ref>", codeflow_core::git::display_text(branch), names.into_iter().map(|name| codeflow_core::git::display_text(&name)).collect::<Vec<_>>().join(", "))),
    }
}

/// Resolve whether a `plan/EPC-NNN-*` branch with competing `integration/EPC-NNN-*`
/// line(s) authoritatively targets the default branch (`main`/`master`), targets
/// one of its epic lines, or is ambiguous and must fail closed.
fn resolve_planning_target_against_lines(
    root: &Path,
    branch: &str,
    head: &str,
    line_entries: &[(String, String)],
    names: &BTreeSet<String>,
) -> Result<Option<String>, String> {
    if !branch.starts_with("plan/") {
        return Ok(None);
    }
    let Some(default_name) = default_work_target(root)
        .map_err(|e| e.to_string())?
        .map(|target| normalize(&target))
    else {
        return Ok(None);
    };
    let Some(default_ref) = default_work_target_ref(root).map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    let Some(default_tip) = rev_parse(root, &default_ref)? else {
        return Ok(None);
    };
    let shown_branch = codeflow_core::git::display_text(branch);
    match planning_branch_target_at_revision(root, branch, head, &default_name, &default_tip)
        .map_err(|e| e.to_string())?
    {
        PlanningBranchTarget::None | PlanningBranchTarget::NotRecordsOnly => Ok(None),
        PlanningBranchTarget::Ambiguous(reason) => Err(format!(
            "planning branch '{shown_branch}' {reason}; pass --into <target> and --base <ref>"
        )),
        PlanningBranchTarget::NonDefault(target) => {
            if names.len() == 1 && names.contains(&target) {
                Ok(Some(target))
            } else {
                let lines = names
                    .iter()
                    .map(|name| codeflow_core::git::display_text(name))
                    .collect::<Vec<_>>()
                    .join(", ");
                Err(format!(
                    "planning branch '{shown_branch}' declares non-default target '{}' alongside epic line(s) {lines}; pass --into <target> and --base <ref>",
                    codeflow_core::git::display_text(&target)
                ))
            }
        }
        PlanningBranchTarget::ExplicitDefault { default_base } => {
            if any_line_not_ancestor_of_default_base(root, head, &default_base, line_entries)? {
                return Err(format!(
                    "planning branch '{shown_branch}' declares '{}' but includes commits from an epic line outside '{}'; pass --into <target> and --base <ref>",
                    codeflow_core::git::display_text(&default_name),
                    codeflow_core::git::display_text(&default_name)
                ));
            }
            Ok(Some(default_name))
        }
        PlanningBranchTarget::RecordsOnlyNoExplicitTarget { default_base } => {
            if default_base_ahead_of_all_lines(root, head, &default_base, line_entries)? {
                Ok(Some(default_name))
            } else {
                Ok(None)
            }
        }
    }
}

/// Whether any competing epic line shares a merge-base with `head` that is not
/// an ancestor of (or equal to) `default_base` — covering both lines ahead of
/// `default_base` and diverged lines merged into `head`.
fn any_line_not_ancestor_of_default_base(
    root: &Path,
    head: &str,
    default_base: &str,
    line_entries: &[(String, String)],
) -> Result<bool, String> {
    let repository = repo::open(root)?.ok_or("repository is absent")?;
    let head_id = repository
        .revparse_single(head)
        .and_then(|o| o.peel_to_commit())
        .map_err(|e| e.to_string())?
        .id();
    let default_base_id = repository
        .revparse_single(default_base)
        .and_then(|o| o.peel_to_commit())
        .map_err(|e| e.to_string())?
        .id();
    for (_, line_sha) in line_entries {
        let line_id = repository
            .revparse_single(line_sha)
            .and_then(|o| o.peel_to_commit())
            .map_err(|e| e.to_string())?
            .id();
        let Some(line_base) =
            history::merge_base_opt(&repository, head_id, line_id).map_err(|e| e.to_string())?
        else {
            continue;
        };
        if line_base != default_base_id
            && !history::descendant_of(&repository, default_base_id, line_base)
                .map_err(|e| e.to_string())?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether `default_base` strictly descends from `merge-base(head, line_sha)`
/// for every competing epic line tip.
fn default_base_ahead_of_all_lines(
    root: &Path,
    head: &str,
    default_base: &str,
    line_entries: &[(String, String)],
) -> Result<bool, String> {
    let repository = repo::open(root)?.ok_or("repository is absent")?;
    let head_id = repository
        .revparse_single(head)
        .and_then(|o| o.peel_to_commit())
        .map_err(|e| e.to_string())?
        .id();
    let default_base_id = repository
        .revparse_single(default_base)
        .and_then(|o| o.peel_to_commit())
        .map_err(|e| e.to_string())?
        .id();
    for (_, line_sha) in line_entries {
        let line_id = repository
            .revparse_single(line_sha)
            .and_then(|o| o.peel_to_commit())
            .map_err(|e| e.to_string())?
            .id();
        let Some(line_base) =
            history::merge_base_opt(&repository, head_id, line_id).map_err(|e| e.to_string())?
        else {
            return Ok(false);
        };
        if line_base == default_base_id
            || !history::descendant_of(&repository, default_base_id, line_base)
                .map_err(|e| e.to_string())?
        {
            return Ok(false);
        }
    }
    Ok(!line_entries.is_empty())
}

/// A commit can identify a destination only through protected or integration branches.
fn target_at_commit(
    root: &Path,
    base: &str,
    branch: &str,
    protected: &[String],
    required: bool,
) -> Result<Option<String>, String> {
    let names = branches(root)?
        .into_iter()
        .filter(|(name, sha)| sha == base && eligible_target(name, branch, protected))
        .map(|(name, _)| name)
        .collect::<BTreeSet<_>>();
    if names.len() > 1 {
        if !required {
            return Ok(None);
        }
        return Err(format!("resolved base commit names several branches: {}; pass --into <target> or --branch <name> with a declared target", names.into_iter().collect::<Vec<_>>().join(", ")));
    }
    Ok(names.into_iter().next())
}

fn eligible_target(target: &str, branch: &str, protected: &[String]) -> bool {
    let name = normalize(target);
    if !codeflow_core::workgraph::is_stable_work_target(&name) {
        return false;
    }
    let policy = super::GitPolicy {
        protected_branches: protected.to_vec(),
        ..Default::default()
    };
    let epic = codeflow_core::workgraph::line_adoption::epic_id(&name);
    if let (Ok(epic), Some(plan)) = (&epic, branch.strip_prefix("plan/")) {
        let plan = format!("integration/{plan}");
        if codeflow_core::workgraph::line_adoption::epic_id(&plan)
            .is_ok_and(|planned| planned != *epic)
        {
            return false;
        }
    }
    policy.branch_is_protected(&name) || epic.is_ok()
}

fn branches(root: &Path) -> Result<Vec<(String, String)>, String> {
    let repo = repo::open(root)?.ok_or("repository is absent")?;
    let mut names = Vec::new();
    for branch in repo.branches(None).map_err(|e| e.to_string())? {
        let (branch, _) = branch.map_err(|e| e.to_string())?;
        if branch.get().symbolic_target_bytes().is_some() {
            continue;
        }
        let Ok(name) = std::str::from_utf8(branch.name_bytes().map_err(|e| e.to_string())?) else {
            // A byte-only name cannot be supplied as CLI branch context.
            continue;
        };
        let name = if branch.get().is_remote() {
            name.split_once('/').map_or(name, |(_, name)| name)
        } else {
            name
        };
        let commit = branch.get().peel_to_commit().map_err(|e| e.to_string())?;
        names.push((name.to_string(), commit.id().to_string()));
    }
    Ok(names)
}

fn check_declared_base(
    root: &Path,
    target: &str,
    branch: &str,
    tip: &str,
    head: &str,
) -> Result<(), String> {
    let repository = repo::open(root)?.ok_or("repository is absent")?;
    let tip_id = repository
        .revparse_single(tip)
        .map_err(|e| e.to_string())?
        .id();
    let head_id = repository
        .revparse_single(head)
        .map_err(|e| e.to_string())?
        .id();
    if normalize(target) == normalize(branch)
        || tip_id == head_id
        || history::descendant_of(&repository, tip_id, head_id).map_err(|e| e.to_string())?
    {
        return Err(format!("declared target '{target}' is the head's branch or contains head {head}; pass --base <ref> for the intended range; nothing was verified"));
    }
    Ok(())
}

fn tracked_range(root: &Path, base: Option<&str>, head: &str) -> Result<bool, String> {
    use codeflow_core::workgraph::work_start::durable_work_tracking_enabled_at;
    Ok(durable_work_tracking_enabled_at(root, head)
        .map_err(|error| format!("cannot read head configuration: {error}"))?
        || base
            .map(|base| durable_work_tracking_enabled_at(root, base))
            .transpose()?
            .unwrap_or(false))
}
