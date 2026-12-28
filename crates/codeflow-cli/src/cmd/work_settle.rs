//! `codeflow work settle` (TSK-1859): the state each record's work calls
//! for, written with `--write`; the `codeflow validate` note; and the
//! lines the landing hooks print. All read only local git state, none of
//! them ever refuses, and only `work settle --write` writes.

use std::path::Path;

use codeflow_core::git::TextBlock;
use codeflow_core::workgraph::record_match::{self, Entry, Listing, Proof};

/// Exit code when the answer is not known (a shallow clone).
const NOT_KNOWN: i32 = 3;

pub(super) fn settle(on: Option<&str>, json: bool, write: bool) -> i32 {
    let root = match super::repo_root() {
        Ok(root) => root,
        Err(error) => {
            eprintln!("codeflow: {error}", error = crate::cmd::shown(&error));
            return 2;
        }
    };
    let listing = match record_match::list(&root, on) {
        Ok(Some(listing)) => listing,
        Ok(None) => {
            eprintln!("work settle: the checkout has no commit to read; pass --on <ref>");
            return 2;
        }
        Err(error) => {
            eprintln!("work settle: error: {}", crate::cmd::shown(&error));
            return 2;
        }
    };
    let changes = record_match::changes(&listing);
    let written = if write {
        record_match::write(&root, &listing.target, &changes)
    } else {
        Vec::new()
    };
    if json {
        let value = serde_json::json!({
            "listing": listing,
            "changes": changes,
            "written": written,
        });
        match serde_json::to_string_pretty(&value) {
            // JSON keeps each value exact (`display_json`, TSK-388).
            Ok(text) => println_block!(TextBlock::json(&text)),
            Err(error) => {
                eprintln!("work settle: error: {error}");
                return 2;
            }
        }
    } else {
        let mut block = render(&listing);
        if write {
            let _ = writeln!(block);
            if written.is_empty() {
                let _ = writeln!(block, "nothing to write");
            }
            for result in &written {
                let _ = writeln!(
                    block,
                    "wrote {}",
                    codeflow_core::git::display_text(&result.line)
                );
            }
        } else if !changes.is_empty() {
            let _ = writeln!(block);
            let _ = writeln!(
                block,
                "`{}` writes these {} state(s)",
                record_match::SETTLE_COMMAND,
                changes.len()
            );
        }
        print_block!(block);
    }
    if listing.known {
        0
    } else {
        NOT_KNOWN
    }
}

/// The listing as plain text, groups in the order a reader acts on them.
#[must_use]
pub(crate) fn render(listing: &Listing) -> TextBlock {
    let mut block = TextBlock::new();
    let _ = writeln!(
        block,
        "work settle: {} at {}",
        codeflow_core::git::display_text(&listing.target),
        &listing.tip[..listing.tip.len().min(12)]
    );
    if let Some(why) = &listing.not_known {
        let _ = writeln!(
            block,
            "not known: {}",
            codeflow_core::git::display_text(why)
        );
        return block;
    }
    let groups: [(&str, &[Entry]); 6] = [
        (
            "Closes (finished record, reviewed work on the default branch)",
            &listing.to_close,
        ),
        (
            "Opens again (complete, and an open line says work goes on)",
            &listing.to_reopen,
        ),
        (
            "Left as it is: close it or write what is open",
            &listing.named,
        ),
        (
            "Not decided (open lines that cannot be read)",
            &listing.undecided,
        ),
        (
            "Partly done (open lines; right as it is)",
            &listing.partly_done,
        ),
        (
            "Merged into a line, not on this branch (right until the line lands)",
            &listing.line_only,
        ),
    ];
    for (title, entries) in groups {
        group(&mut block, title, entries, &listing.target);
    }
    if groups.iter().all(|(_, entries)| entries.is_empty()) {
        let _ = writeln!(block, "every record's state matches its merged work");
    }
    block
}

fn group(block: &mut TextBlock, title: &str, entries: &[Entry], target: &str) {
    if entries.is_empty() {
        return;
    }
    let _ = writeln!(block);
    let _ = writeln!(block, "{title}: {}", entries.len());
    for entry in entries {
        let _ = writeln!(
            block,
            "- {} ({} {}): {}",
            entry.id,
            entry.kind,
            entry.status,
            codeflow_core::git::display_text(&entry.title)
        );
        if let Some(line) = &entry.line {
            let _ = writeln!(
                block,
                "  merged into {}, not on {}",
                codeflow_core::git::display_text(line),
                codeflow_core::git::display_text(target)
            );
        }
        if !entry.open.is_empty() {
            let _ = writeln!(block, "  open: {}", entry.open.join(", "));
        }
        if let Some(landed) = &entry.landed {
            let _ = writeln!(
                block,
                "  landed: reviewed {} in {} on {}",
                &landed.reviewed[..landed.reviewed.len().min(12)],
                &landed.commit[..landed.commit.len().min(12)],
                landed.day
            );
        }
        if let Some(problem) = &entry.problem {
            let _ = writeln!(
                block,
                "  why: {}",
                codeflow_core::git::display_text(problem)
            );
        }
        if !entry.tasks.is_empty() {
            let _ = writeln!(block, "  tasks: {}", entry.tasks.join(", "));
        }
        for proof in entry.proof.iter().take(3) {
            let _ = writeln!(block, "  proof: {}", shown(proof));
        }
        if entry.proof.len() > 3 {
            let _ = writeln!(block, "  and {} more", entry.proof.len() - 3);
        }
    }
}

fn shown(proof: &Proof) -> String {
    let mut parts = vec![
        proof.commit.chars().take(12).collect::<String>(),
        proof.day.clone(),
    ];
    if let Some(pr) = proof.pull_request {
        parts.push(format!("#{pr}"));
    }
    if let Some(branch) = &proof.branch {
        parts.push(codeflow_core::git::display_text(branch));
    }
    parts.push(codeflow_core::git::display_text(&proof.subject));
    parts.join(" ")
}

/// The `codeflow validate` step (TSK-1859): each record whose state does not
/// match its work is a note naming the command that corrects it. It never
/// fails validate.
pub(crate) fn validate_step(root: &Path) {
    let listing = match record_match::list(root, None) {
        Ok(Some(listing)) => listing,
        Ok(None) => return,
        Err(error) => {
            eprintln!(
                "validate: note: cannot read whether records match their work: {}",
                crate::cmd::shown(&error)
            );
            return;
        }
    };
    if let Some(why) = &listing.not_known {
        eprintln!(
            "validate: note: whether records match their work is not known: {}",
            codeflow_core::git::display_text(why)
        );
        return;
    }
    let changes = record_match::changes(&listing);
    for change in &changes {
        eprintln!(
            "validate: note: state to write, {}",
            codeflow_core::git::display_text(&change.describe(&listing.target))
        );
    }
    for entry in listing.named.iter().chain(&listing.undecided) {
        eprintln!(
            "validate: note: {} is left {}: {}",
            entry.id,
            entry.status,
            codeflow_core::git::display_text(entry.problem.as_deref().unwrap_or("not decided"))
        );
    }
    if !changes.is_empty() {
        eprintln!(
            "validate: note: {} record state(s) do not match their merged work; `{}` writes them",
            changes.len(),
            record_match::SETTLE_COMMAND
        );
    }
}

/// The landing step of `pre-merge-commit`, and of `pre-commit` when it
/// concludes a merge (TSK-1859): one line per open task the merge names
/// whose record keeps nothing open. It writes and stages nothing, and it
/// never blocks.
pub(super) fn on_merge(root: &Path, report: &mut codeflow_core::hooks::git_hook::StageReport) {
    let action = match std::env::var("GIT_REFLOG_ACTION") {
        Ok(action) => Some(action),
        Err(std::env::VarError::NotPresent) => None,
        // Git writes the merged names as given; names that are not text
        // cannot be read, so only the merge's own commits are read.
        Err(std::env::VarError::NotUnicode(_)) => {
            report.status.push(
                "record state: the merged names are not text; only the merge's commits are read"
                    .to_string(),
            );
            None
        }
    };
    let notes =
        record_match::merge_in_progress(root, action.as_deref()).and_then(|merge| match merge {
            Some(merge) => record_match::landing_notes(root, &merge),
            None => Ok(None),
        });
    match notes {
        Ok(None) => {}
        Ok(Some(lines)) => {
            for line in &lines {
                report.status.push(format!(
                    "record state: {}",
                    codeflow_core::git::display_text(line)
                ));
            }
        }
        Err(error) => report.status.push(format!(
            "record state: not read, {}; `{}` shows it later",
            crate::cmd::shown(&error),
            record_match::SETTLE_COMMAND
        )),
    }
}
