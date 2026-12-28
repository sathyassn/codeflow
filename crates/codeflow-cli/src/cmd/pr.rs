//! Local pull request diagnostics. Shadow mode leaves each finding advisory.

use std::path::{Path, PathBuf};

use clap::{Args, Subcommand};
use codeflow_core::hooks::{
    git_hook::{commit_msg_from, MessageSource},
    repo::{current_branch_name, open},
    GitPolicy, Policy,
};
use codeflow_core::workgraph::{
    history,
    record_text::{has_section_content, outcome_line, read_markdown, OutcomeLine},
};
use git2::{DiffFindOptions, DiffOptions, Oid, Repository, StatusOptions};

const REVIEW_NOTES: &str = ".codeflow/review-notes.md";
const REVIEW_NOTES_MAX_LINES: usize = 50;
const DIFF_MAX_LINES: usize = 1_500;
const DIFF_MAX_FILES: usize = 15;
const MAX_MARKDOWN_BYTES: u64 = 1024 * 1024;

#[derive(Args, Debug)]
pub struct PrArgs {
    #[command(subcommand)]
    command: PrCommand,
}

#[derive(Subcommand, Debug)]
enum PrCommand {
    /// Report local readiness for a pull request. Findings are advisory by default.
    Preflight {
        /// Return exit status 1 when any check reports a finding.
        #[arg(long)]
        strict: bool,
        /// Compare committed changes against the merge base with this local revision.
        /// Defaults to the local origin HEAD, then the policy's default base branch.
        #[arg(long, value_name = "REF")]
        base: Option<String>,
        /// Read outcomes and failure boundaries from this Markdown task or spec file.
        #[arg(long, value_name = "FILE")]
        spec: Option<PathBuf>,
    },
}

type Check = Result<String, String>;

pub fn run(args: &PrArgs, cwd: &Path) -> i32 {
    use codeflow_core::terminal::{stdout_style, Line, Sign};
    let PrCommand::Preflight { strict, base, spec } = &args.command;
    let style = stdout_style();
    let mode = if *strict { "STRICT" } else { "SHADOW" };
    println!("codeflow pr preflight [{mode}]");
    let mut findings = 0;
    let mut report = |name: &str, result: Check| match result {
        Ok(detail) => {
            let mut line = Line::new();
            line.token(&Sign::Approved.with_word("Passed", style));
            line.text(&format!(" {name} | {detail}"));
            println_line!(line);
        }
        Err(detail) => {
            findings += 1;
            let mut line = Line::new();
            if *strict {
                line.token(&Sign::Failed.token(style));
            } else {
                line.token(&Sign::NeedsYou.with_word("Shadow warning", style));
            }
            line.text(&format!(" {name} | {detail}"));
            println_line!(line);
        }
    };

    match open(cwd) {
        Ok(Some(repo)) if repo.workdir().is_some() => {
            diagnose(&repo, cwd, base.as_deref(), spec.as_deref(), &mut report);
        }
        Ok(_) => report("repository", Err("run from a Git worktree".into())),
        Err(error) => report("repository", Err(error)),
    }
    println!("{mode} findings | {findings}");
    i32::from(*strict && findings != 0)
}

fn diagnose(
    repo: &Repository,
    cwd: &Path,
    base: Option<&str>,
    spec: Option<&Path>,
    report: &mut impl FnMut(&str, Check),
) {
    let root = repo.workdir().expect("preflight requires a worktree");
    report("worktree", worktree(repo));
    report("review-notes", review_notes(root));
    report("outcomes-and-failure-boundaries", spec_sections(cwd, spec));

    let policy = Policy::load(root);
    let git = policy.as_ref().map(|policy| &policy.git);
    report(
        "branch",
        git.map_err(Clone::clone)
            .and_then(|policy| branch(repo, policy)),
    );
    let _judgment = history::judgment();
    let range = (|| {
        let head = git_result(repo.head().and_then(|reference| reference.peel_to_commit()))?.id();
        let (target, name) = base_commit(repo, base, git.ok())?;
        Ok::<_, String>((
            git_result(history::merge_base(repo, head, target))?,
            head,
            name,
        ))
    })();
    match range {
        Ok((merge_base, head, name)) => {
            report("base", Ok(format!("{name} at merge base {merge_base}")));
            report(
                "commits",
                git.map_err(Clone::clone)
                    .and_then(|policy| commits(repo, merge_base, head, policy)),
            );
            report("diff-size", diff_size(repo, merge_base, head));
        }
        Err(error) => {
            report("base", Err(error));
            for check in ["commits", "diff-size"] {
                report(check, Err("requires a readable HEAD and merge base".into()));
            }
        }
    }
}

fn worktree(repo: &Repository) -> Check {
    let mut options = StatusOptions::new();
    options
        .include_untracked(true)
        .include_ignored(false)
        .update_index(false);
    if git_result(repo.statuses(Some(&mut options)))?.is_empty() {
        Ok("clean".into())
    } else {
        Err("contains staged, unstaged, or untracked changes".into())
    }
}

fn branch(repo: &Repository, policy: &GitPolicy) -> Check {
    let name = current_branch_name(repo)?.ok_or("HEAD is detached")?;
    let name = name.rule_text().map_err(|_| "branch name is not UTF-8")?;
    if policy.branch_is_protected(name) {
        Err("check out a branch for the pull request".into())
    } else if !policy.branch_name_ok(name) {
        Err("branch name needs a prefix allowed by project policy".into())
    } else {
        Ok(name.into())
    }
}

fn base_commit(
    repo: &Repository,
    base: Option<&str>,
    policy: Option<&GitPolicy>,
) -> Result<(Oid, String), String> {
    if let Some(base) = base {
        let commit = git_result(
            repo.revparse_single(base)
                .and_then(|object| object.peel_to_commit()),
        )?;
        return Ok((commit.id(), base.into()));
    }
    let policy_branch = policy.and_then(GitPolicy::default_base_branch);
    let candidates = std::iter::once("refs/remotes/origin/HEAD".to_owned()).chain(
        policy_branch.into_iter().flat_map(|name| {
            [
                format!("refs/remotes/origin/{name}"),
                format!("refs/heads/{name}"),
            ]
        }),
    );
    for name in candidates {
        match repo
            .find_reference(&name)
            .and_then(|reference| reference.peel_to_commit())
        {
            Ok(commit) => return Ok((commit.id(), name)),
            Err(error) if error.code() == git2::ErrorCode::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    Err("no local default base found. Supply --base <REF>".into())
}

fn commits(repo: &Repository, base: Oid, head: Oid, policy: &GitPolicy) -> Check {
    let mut walk = git_result(history::revwalk(repo))?;
    git_result(walk.push(head))?;
    git_result(walk.hide(base))?;
    let mut count = 0;
    let mut issues = 0;
    for id in walk {
        let id = git_result(id)?;
        let commit = git_result(repo.find_commit(id))?;
        count += 1;
        let Some(message) = commit
            .message()
            .ok()
            .filter(|message| !message.as_bytes().iter().all(u8::is_ascii_whitespace))
        else {
            issues += 1;
            continue;
        };
        let result = commit_msg_from(
            policy,
            message,
            git_result(history::parents(repo, &commit))?.len() > 1,
            &MessageSource::CommittedSha(id.to_string()),
        );
        issues += usize::from(!result.violations.is_empty());
    }
    if count == 0 {
        Err("no commits ahead of the merge base".into())
    } else if issues == 0 {
        Ok(format!("{count} commit(s) checked"))
    } else {
        Err(format!(
            "{issues} of {count} commit(s) have message findings"
        ))
    }
}

fn diff_size(repo: &Repository, base: Oid, head: Oid) -> Check {
    let before = git_result(repo.find_commit(base).and_then(|commit| commit.tree()))?;
    let after = git_result(repo.find_commit(head).and_then(|commit| commit.tree()))?;
    let mut options = DiffOptions::new();
    options.include_typechange(true).context_lines(0);
    let mut diff =
        git_result(repo.diff_tree_to_tree(Some(&before), Some(&after), Some(&mut options)))?;
    git_result(diff.find_similar(Some(DiffFindOptions::new().renames(true))))?;
    let stats = git_result(diff.stats())?;
    let files = stats.files_changed();
    let lines = stats.insertions() + stats.deletions();
    let detail = format!("{files} changed file(s), {lines} added or removed line(s)");
    if files > DIFF_MAX_FILES || lines > DIFF_MAX_LINES {
        Err(format!(
            "{detail}. Use two-pass review above {DIFF_MAX_FILES} files or {DIFF_MAX_LINES} lines"
        ))
    } else {
        Ok(detail)
    }
}

fn git_result<T>(result: Result<T, git2::Error>) -> Result<T, String> {
    result.map_err(|error| error.to_string())
}

fn review_notes(root: &Path) -> Check {
    let Some(notes) = read_markdown(&root.join(REVIEW_NOTES), MAX_MARKDOWN_BYTES)
        .map_err(|error| format!("cannot read {REVIEW_NOTES} ({error})"))?
    else {
        return Ok(format!("optional {REVIEW_NOTES} is absent"));
    };
    let lines =
        notes.matches('\n').count() + usize::from(!notes.is_empty() && !notes.ends_with('\n'));
    if lines > REVIEW_NOTES_MAX_LINES {
        Err(format!(
            "{REVIEW_NOTES} has {lines} lines. The limit is {REVIEW_NOTES_MAX_LINES}"
        ))
    } else {
        Ok(format!("{REVIEW_NOTES} has {lines} line(s)"))
    }
}

fn spec_sections(cwd: &Path, spec: Option<&Path>) -> Check {
    let path = spec.ok_or("supply the task or spec with --spec <FILE>")?;
    let text = read_markdown(&cwd.join(path), MAX_MARKDOWN_BYTES)
        .map_err(|error| format!("cannot read task or spec ({error})"))?
        .ok_or("task or spec file is missing")?;
    check_spec_sections(&text)
}

fn check_spec_sections(text: &str) -> Check {
    let outcomes = outcome_line(text) == OutcomeLine::Stated
        || ["## Outcomes", "## Behavior"]
            .iter()
            .any(|heading| has_section_content(text, heading));
    let boundaries = has_section_content(text, "## Failure boundaries")
        || has_section_content(text, "## Edge cases");
    match (outcomes, boundaries) {
        (true, true) => Ok("outcome and failure-boundary sections have content".into()),
        (false, false) => Err("add an Outcome, Outcomes, or Behavior section and a Failure boundaries or Edge cases section".into()),
        (false, true) => Err("add an Outcome, Outcomes, or Behavior section with observable results".into()),
        (true, false) => Err("add a Failure boundaries or Edge cases section that states what happens on failure".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::check_spec_sections;

    #[test]
    fn reads_spec_headings_and_ignores_template_comments() {
        let spec = "## Behavior\n\nUsers see their import count.\n\n## Edge cases\n\n\
            Malformed input stops the import before records are written.";
        assert!(check_spec_sections(spec).is_ok());
        let template = "## Behavior\n\n<!-- State the behavior. -->\n\n## Edge cases\n\nTODO";
        assert!(check_spec_sections(template).is_err());
    }
}
