//! A records-only range that only removes or narrows a standalone task's
//! dependency edges.
//!
//! Work admission reads a task's edges at the merge-base, so a pull request
//! that removes an open edge was refused for the very edge it removes. Such
//! a range starts no work: it changes one record and nothing else. This
//! module proves that shape, so admission can judge the range without
//! requiring the edges the target still holds to be met. Code work on the
//! task is admitted only once the narrowed record is on the target.
//!
//! The proof fails closed: anything it cannot read, or any change beyond
//! the edges, leaves the ordinary dependency check in force.

use git2::{Delta, FileMode, Oid, Repository};

use super::deps::{parse_dependencies, Dependency, DependencyKind};
use super::lifecycle::RecordView;
use super::work_start::{record_kind_for_tree_path, RecordKind};

/// Whether the tree change from `base` to `head` is exactly one edit to the
/// record of standalone task `task_id`, at the same path, and that edit only
/// removes or narrows its `depends_on` edges.
///
/// An edge narrows when a code edge becomes a research or decision edge
/// with a pin, or when an unpinned research or decision edge gains a pin.
/// At least one edge must be removed or narrowed; kept edges may be
/// reordered. Adding an edge, naming one twice, changing a pin or a kind
/// any other way, or touching another field, the body or another file is
/// not this shape.
pub(crate) fn only_narrows_edges(repo: &Repository, base: Oid, head: Oid, task_id: &str) -> bool {
    proven(repo, base, head, task_id).unwrap_or(false)
}

fn proven(repo: &Repository, base: Oid, head: Oid, task_id: &str) -> Result<bool, String> {
    let Some((path, old_oid, new_oid)) = single_modified_task_record(repo, base, head)? else {
        return Ok(false);
    };
    let read_blob = |oid: Oid| -> Result<String, String> {
        let blob = repo
            .find_blob(oid)
            .map_err(|error| error.message().to_string())?;
        std::str::from_utf8(blob.content())
            .map(str::to_string)
            .map_err(|error| error.to_string())
    };
    let old_content = read_blob(old_oid)?;
    let new_content = read_blob(new_oid)?;
    let before = RecordView::parse(RecordKind::Task, &path, &old_content)?;
    let after = RecordView::parse(RecordKind::Task, &path, &new_content)?;
    if before.id != task_id
        || after.id != task_id
        || !standalone_task(&before)
        || !standalone_task(&after)
    {
        return Ok(false);
    }
    let (Ok((mut old_fields, old_body)), Ok((mut new_fields, new_body))) = (
        crate::validate::parse_frontmatter(before.content.as_bytes()),
        crate::validate::parse_frontmatter(after.content.as_bytes()),
    ) else {
        return Ok(false);
    };
    let old_edges = parse_dependencies(old_fields.remove("depends_on").as_ref())?;
    let new_edges = parse_dependencies(new_fields.remove("depends_on").as_ref())?;
    if old_body != new_body || old_fields != new_fields || old_edges == new_edges {
        return Ok(false);
    }
    Ok(narrows(&old_edges, &new_edges))
}

fn standalone_task(record: &RecordView) -> bool {
    record.kind == RecordKind::Task && record.epic_id.is_none()
}

fn is_regular_blob(mode: FileMode) -> bool {
    matches!(mode, FileMode::Blob | FileMode::BlobExecutable)
}

/// If the range's only tree change is a modification of one regular-file
/// task record at the same path, return its path and before/after blob ids.
fn single_modified_task_record(
    repo: &Repository,
    base: Oid,
    head: Oid,
) -> Result<Option<(String, Oid, Oid)>, String> {
    let tree = |id: Oid| {
        repo.find_commit(id)
            .and_then(|commit| commit.tree())
            .map_err(|error| error.message().to_string())
    };
    let diff = repo
        .diff_tree_to_tree(Some(&tree(base)?), Some(&tree(head)?), None)
        .map_err(|error| error.message().to_string())?;
    let mut deltas = diff.deltas();
    let Some(delta) = deltas.next() else {
        return Ok(None);
    };
    if deltas.next().is_some() || delta.status() != Delta::Modified {
        return Ok(None);
    }
    let old_file = delta.old_file();
    let new_file = delta.new_file();
    if !is_regular_blob(old_file.mode()) || !is_regular_blob(new_file.mode()) {
        return Ok(None);
    }
    let (Some(old_path), Some(new_path)) = (old_file.path_bytes(), new_file.path_bytes()) else {
        return Ok(None);
    };
    if old_path != new_path {
        return Ok(None);
    }
    let Ok(path) = std::str::from_utf8(old_path) else {
        return Ok(None);
    };
    if record_kind_for_tree_path(path) != Some(RecordKind::Task) {
        return Ok(None);
    }
    Ok(Some((path.to_string(), old_file.id(), new_file.id())))
}

/// Every new edge names a task the old list names once, keeps that edge or
/// narrows it, names no task twice, and removes or narrows at least one edge.
fn narrows(old: &[Dependency], new: &[Dependency]) -> bool {
    let mut seen = std::collections::BTreeSet::new();
    let mut narrowed_any = new.len() < old.len();
    for edge in new {
        let mut matching = old.iter().filter(|was| was.id == edge.id);
        let (Some(was), None) = (matching.next(), matching.next()) else {
            return false;
        };
        if !seen.insert(edge.id.as_str()) {
            return false;
        }
        if narrowed(was, edge) {
            narrowed_any = true;
        } else if edge != was {
            return false;
        }
    }
    narrowed_any
}

fn narrowed(was: &Dependency, now: &Dependency) -> bool {
    let pinned_kind = matches!(
        now.kind,
        DependencyKind::Research | DependencyKind::Decision
    );
    match was.kind {
        DependencyKind::Code => pinned_kind && now.pin.is_some(),
        DependencyKind::Research | DependencyKind::Decision => {
            now.kind == was.kind && was.pin.is_none() && now.pin.is_some()
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::super::work_start::{check_work_admission, check_work_start, WorkStartError};

    const OPEN: &str = "---\nid: TSK-001\nepic_id: null\nstandalone_reason: a bounded repair\nintegration_target: main\ntitle: predecessor\nstatus: in-progress\nwork_type: feat\nspecs: []\ndepends_on: []\ncreated: 2026-12-11\n---\n";
    const WAITING: &str = "---\nid: TSK-002\nepic_id: null\nstandalone_reason: a bounded repair\nintegration_target: main\ntitle: work\nstatus: todo\nwork_type: feat\nspecs: []\ndepends_on: [TSK-001]\ncreated: 2026-12-11\n---\n\n## Outcome\n\nThe work.\n";
    const TASK: &str = "project-management/tasks/TSK-002.md";

    fn git(root: &Path, args: &[&str]) {
        let status = crate::git::command()
            .arg("-C")
            .arg(root)
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    /// A target where standalone TSK-002 waits on open TSK-001, and a task
    /// branch for TSK-002 cut from it.
    fn fixture(waiting: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q", "-b", "main"]);
        git(root, &["config", "user.email", "test@example.com"]);
        git(root, &["config", "user.name", "Test"]);
        fs::create_dir_all(root.join("project-management/tasks")).unwrap();
        fs::write(root.join("project-management/tasks/TSK-001.md"), OPEN).unwrap();
        fs::write(root.join(TASK), waiting).unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-q", "-m", "plan"]);
        git(root, &["switch", "-q", "-c", "task/TSK-002-edges"]);
        dir
    }

    fn edit_record(root: &Path, from: &str, to: &str) {
        let text = fs::read_to_string(root.join(TASK)).unwrap();
        assert!(text.contains(from), "{from}");
        fs::write(root.join(TASK), text.replacen(from, to, 1)).unwrap();
    }

    fn commit_all(root: &Path, message: &str) {
        git(root, &["add", "-A"]);
        git(root, &["commit", "-q", "-m", message]);
    }

    fn admit(root: &Path) -> Result<super::super::WorkStartReport, WorkStartError> {
        check_work_admission(root, "TSK-002", "main", "task/TSK-002-edges", "HEAD")
    }

    fn pin(root: &Path) -> String {
        let out = crate::git::command()
            .arg("-C")
            .arg(root)
            .args(["rev-parse", "main"])
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    #[test]
    fn a_range_that_only_removes_an_open_edge_is_admitted() {
        let dir = fixture(WAITING);
        let root = dir.path();
        edit_record(root, "depends_on: [TSK-001]", "depends_on: []");
        commit_all(root, "docs(records): drop the edge");
        let report = admit(root).expect("the edge removal starts no work");
        // The report names the edges the target holds, not the head's.
        assert_eq!(report.dependencies, vec!["TSK-001".to_string()]);
    }

    #[test]
    fn a_code_edge_narrowed_to_a_pinned_research_edge_is_admitted() {
        let dir = fixture(WAITING);
        let root = dir.path();
        let to = format!(
            "depends_on: [{{id: TSK-001, kind: research, pin: \"{}\"}}]",
            pin(root)
        );
        edit_record(root, "depends_on: [TSK-001]", &to);
        commit_all(root, "docs(records): narrow the edge");
        assert!(admit(root).is_ok());
    }

    #[test]
    fn code_work_on_a_task_with_an_open_edge_is_still_refused() {
        // Code alone, and code with the edge removal in the same range: the
        // target's edges still apply to both.
        for drop_edge in [false, true] {
            let dir = fixture(WAITING);
            let root = dir.path();
            if drop_edge {
                edit_record(root, "depends_on: [TSK-001]", "depends_on: []");
            }
            fs::write(root.join("lib.rs"), "pub fn work() {}\n").unwrap();
            commit_all(root, "feat: build the work");
            assert!(
                matches!(
                    admit(root),
                    Err(WorkStartError::DependencyIncomplete { .. })
                ),
                "drop_edge={drop_edge}"
            );
        }
    }

    #[test]
    fn local_work_start_still_reads_the_target_edges() {
        let dir = fixture(WAITING);
        let root = dir.path();
        edit_record(root, "depends_on: [TSK-001]", "depends_on: []");
        commit_all(root, "docs(records): drop the edge");
        assert!(matches!(
            check_work_start(root, "TSK-002", "main"),
            Err(WorkStartError::DependencyIncomplete { .. })
        ));
    }

    #[test]
    fn any_other_record_change_keeps_the_dependency_check() {
        let cases: [(&str, &str, &str); 5] = [
            // Another field changes with the edge.
            (
                "depends_on: [TSK-001]\n",
                "depends_on: []\n",
                "title: work\n",
            ),
            // The body changes with the edge.
            ("depends_on: [TSK-001]\n", "depends_on: []\n", "The work.\n"),
            // An edge is added.
            (
                "depends_on: [TSK-001]\n",
                "depends_on: [TSK-001, TSK-003]\n",
                "",
            ),
            // A code edge becomes an unpinned research edge.
            (
                "depends_on: [TSK-001]\n",
                "depends_on: [{id: TSK-001, kind: research}]\n",
                "",
            ),
            // The edge is named twice.
            (
                "depends_on: [TSK-001]\n",
                "depends_on: [TSK-001, TSK-001]\n",
                "",
            ),
        ];
        for (from, to, also) in cases {
            let dir = fixture(WAITING);
            let root = dir.path();
            edit_record(root, from, to);
            if !also.is_empty() {
                edit_record(root, also, &also.replace("work", "changed work"));
            }
            commit_all(root, "docs(records): change more than the edges");
            assert!(admit(root).is_err(), "{to} {also}");
        }
    }

    #[test]
    fn a_second_file_in_the_range_keeps_the_dependency_check() {
        let dir = fixture(WAITING);
        let root = dir.path();
        edit_record(root, "depends_on: [TSK-001]", "depends_on: []");
        fs::write(root.join("NOTES.md"), "a note\n").unwrap();
        commit_all(root, "docs(records): drop the edge with a note");
        assert!(matches!(
            admit(root),
            Err(WorkStartError::DependencyIncomplete { .. })
        ));
    }

    #[test]
    fn an_epic_task_changes_its_edges_through_the_epic_amendment() {
        let epic_task = WAITING
            .replace("epic_id: null", "epic_id: EPC-001")
            .replace(
                "standalone_reason: a bounded repair",
                "standalone_reason: null",
            );
        let dir = fixture(&epic_task);
        let root = dir.path();
        git(root, &["switch", "-q", "main"]);
        fs::create_dir_all(root.join("project-management/epics")).unwrap();
        fs::write(
            root.join("project-management/epics/EPC-001.md"),
            "---\nid: EPC-001\ntitle: outcome\nstatus: in-progress\nwork_type: feat\nspecs: []\ncreated: 2026-12-11\n---\n",
        )
        .unwrap();
        commit_all(root, "plan the epic");
        git(root, &["switch", "-q", "task/TSK-002-edges"]);
        git(root, &["merge", "-q", "--no-edit", "main"]);
        edit_record(root, "depends_on: [TSK-001]", "depends_on: []");
        commit_all(root, "docs(records): drop the edge");
        assert!(matches!(
            admit(root),
            Err(WorkStartError::DependencyIncomplete { .. })
        ));
    }

    #[test]
    fn adding_a_missing_pin_or_narrowing_to_decision_is_admitted() {
        for (initial, narrowed_kind) in [
            ("depends_on: [TSK-001]", "decision"),
            ("depends_on: [{id: TSK-001, kind: research}]", "research"),
            ("depends_on: [{id: TSK-001, kind: decision}]", "decision"),
        ] {
            let waiting = WAITING.replace("depends_on: [TSK-001]", initial);
            let dir = fixture(&waiting);
            let root = dir.path();
            let to = format!(
                "depends_on: [{{id: TSK-001, kind: {narrowed_kind}, pin: \"{}\"}}]",
                pin(root)
            );
            edit_record(root, initial, &to);
            commit_all(root, "docs(records): pin the edge");
            assert!(admit(root).is_ok(), "{initial} -> {to}");
        }
    }

    #[test]
    fn pure_reordering_is_refused_while_reordering_with_a_drop_is_admitted() {
        let open_third = OPEN.replace("id: TSK-001", "id: TSK-003");
        let waiting = WAITING.replace("depends_on: [TSK-001]", "depends_on: [TSK-001, TSK-003]");
        let dir = fixture(&waiting);
        let root = dir.path();
        git(root, &["switch", "-q", "main"]);
        fs::write(
            root.join("project-management/tasks/TSK-003.md"),
            &open_third,
        )
        .unwrap();
        commit_all(root, "plan third");
        git(root, &["switch", "-q", "task/TSK-002-edges"]);
        git(root, &["merge", "-q", "--no-edit", "main"]);
        edit_record(
            root,
            "depends_on: [TSK-001, TSK-003]",
            "depends_on: [TSK-003, TSK-001]",
        );
        commit_all(root, "docs(records): reorder only");
        assert!(matches!(
            admit(root),
            Err(WorkStartError::DependencyIncomplete { .. })
        ));

        edit_record(
            root,
            "depends_on: [TSK-003, TSK-001]",
            "depends_on: [TSK-003]",
        );
        commit_all(root, "docs(records): drop TSK-001");
        assert!(admit(root).is_ok());
    }

    #[test]
    fn changing_a_pin_or_kind_or_widening_keeps_the_dependency_check() {
        let initial = "depends_on: [{id: TSK-001, kind: research, pin: \"0123abcd\"}]";
        let waiting = WAITING.replace("depends_on: [TSK-001]", initial);
        for to in [
            // Replacing an existing pin with another pin.
            "depends_on: [{id: TSK-001, kind: research, pin: \"fedcba98\"}]",
            // Changing kind between research and decision.
            "depends_on: [{id: TSK-001, kind: decision, pin: \"0123abcd\"}]",
            // Widening back to a code edge.
            "depends_on: [TSK-001]",
            // Removing the pin (widening).
            "depends_on: [{id: TSK-001, kind: research}]",
        ] {
            let dir = fixture(&waiting);
            let root = dir.path();
            edit_record(root, initial, to);
            commit_all(root, "docs(records): non-narrowing edge edit");
            assert!(admit(root).is_err(), "{to}");
        }
    }
}
