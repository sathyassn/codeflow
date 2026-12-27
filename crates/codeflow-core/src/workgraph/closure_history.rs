//! Check whether a reopen invalidated an otherwise qualifying task landing.

use git2::{Oid, Repository};

use super::acceptance::blob_at;
use super::history;
use super::lifecycle::{reopened_in_range, Graph, RecordView};
use super::record_text::reopen_reasons;
use super::work_start::RecordKind;

/// Return whether a task reopened after its landing or is being reopened in
/// the current record. The caller must supply an authoritative tip.
///
/// # Errors
/// The history or task identity cannot be read at either endpoint, or the
/// candidate is outside the history of the target.
pub fn reopened_since_landing(
    repo: &Repository,
    landing: Oid,
    tip: Oid,
    current: &RecordView,
) -> Result<bool, String> {
    history::check(repo).map_err(|error| error.to_string())?;
    if tip != landing
        && !history::descendant_of(repo, tip, landing).map_err(|error| error.to_string())?
    {
        return Err(format!("landing {landing} is outside the target's history"));
    }
    let at = |oid| {
        let content = blob_at(repo, oid, &current.path)?
            .ok_or_else(|| format!("{} is missing at {oid}", current.path))?;
        let record = RecordView::parse(RecordKind::Task, &current.path, &content)?;
        if record.id != current.id {
            return Err(format!("{} has a different task id at {oid}", current.path));
        }
        Ok(record)
    };
    let landed = at(landing)?;
    let target = if tip == landing {
        landed.clone()
    } else {
        at(tip)?
    };
    if marks_reopen(&landed, &target) || marks_reopen(&target, current) {
        return Ok(true);
    }

    // The lifecycle range check normally looks at complete endpoint
    // records. Test the prospective completion even when its record is open.
    let mut candidate = target;
    candidate.status = "complete".into();
    let graph = Graph::default().with(candidate);
    reopened_in_range(repo, &landing.to_string(), Some(&tip.to_string()), &graph)
        .map(|reopened| reopened.contains(&current.id))
}

fn marks_reopen(before: &RecordView, after: &RecordView) -> bool {
    if before.status == "complete" && after.status != "complete" {
        return true;
    }
    let archived = |record: &RecordView| {
        record
            .superseded_blocks()
            .into_iter()
            .map(|block| block.inner)
            .collect::<Vec<_>>()
    };
    reopen_reasons(&before.body) != reopen_reasons(&after.body)
        || archived(before) != archived(after)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    const PATH: &str = "project-management/tasks/TSK-1834.md";

    fn record(status: &str, closeout: &str) -> String {
        format!("---\nid: TSK-1834\nstatus: {status}\n---\n\n# Task\n\n## Closeout\n\n{closeout}")
    }

    fn commit(repo: &Repository, status: &str) -> Oid {
        let root = repo.workdir().unwrap();
        std::fs::create_dir_all(root.join("project-management/tasks")).unwrap();
        std::fs::write(root.join(PATH), record(status, "")).unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(Path::new(PATH)).unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        let parent = repo.head().ok().map(|head| head.peel_to_commit().unwrap());
        let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
        repo.commit(
            Some("HEAD"),
            &signature,
            &signature,
            "fixture",
            &tree,
            &parent.iter().collect::<Vec<_>>(),
        )
        .unwrap()
    }

    #[test]
    fn a_reclose_with_identical_record_text_does_not_restore_an_old_landing() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(dir.path()).unwrap();
        let landed = commit(&repo, "complete");
        let current = RecordView::parse(RecordKind::Task, PATH, &record("complete", "")).unwrap();
        assert!(!reopened_since_landing(&repo, landed, landed, &current).unwrap());
        commit(&repo, "todo");
        let reclosed = commit(&repo, "complete");
        assert!(reopened_since_landing(&repo, landed, reclosed, &current).unwrap());
        assert!(!reopened_since_landing(&repo, reclosed, reclosed, &current).unwrap());
        assert!(reopened_since_landing(&repo, reclosed, landed, &current).is_err());
        assert!(reopened_since_landing(&repo, Oid::ZERO_SHA1, reclosed, &current).is_err());
    }

    #[test]
    fn a_reopen_in_the_worktree_voids_the_landing() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(dir.path()).unwrap();
        let landed = commit(&repo, "complete");
        let current = RecordView::parse(
            RecordKind::Task,
            PATH,
            &record("todo", "- reopened: regression\n"),
        )
        .unwrap();
        assert!(reopened_since_landing(&repo, landed, landed, &current).unwrap());
    }
}
