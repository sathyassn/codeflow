//! Joined merges (batch merge, squash, and integration line) where task A
//! changes only records and task B changes product files, plus neighbour cases
//! where task A has real product work, lands alone, or is reverted later.
//!
//! Right answer for a records-only task A: not done (or "needs a look"),
//! never done or closed because of B's product files.

#[allow(dead_code)]
#[path = "support/git_isolation.rs"]
mod git_isolation;

use std::path::Path;

use codeflow_core::board::doc::{Board, OnMainValue};
use codeflow_core::board::export::{self, Options};
use codeflow_core::board::model::{ReasonKey, State};
use codeflow_core::board::online::{ClosureApproval, ClosureChecks, ClosureRequest};
use codeflow_core::workgraph::closed::{Closure, TaskClosures};
use codeflow_core::workgraph::lifecycle::RecordView;
use codeflow_core::workgraph::record_match;
use codeflow_core::workgraph::status_verb;
use codeflow_core::workgraph::work_release;
use codeflow_core::workgraph::RecordKind;
use git2::{Oid, Repository, Signature};

const FIXTURE_TIME: i64 = 1_766_000_000;

struct Fixture {
    dir: tempfile::TempDir,
    home: tempfile::TempDir,
    repo: Repository,
    step: i64,
}

impl Fixture {
    fn new() -> Self {
        git_isolation::isolate_git();
        let dir = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let repo = Repository::init(dir.path()).unwrap();
        let mut config = repo.config().unwrap();
        config.set_str("user.name", "Fixture").unwrap();
        config
            .set_str("user.email", "fixture@example.invalid")
            .unwrap();
        config.set_bool("commit.gpgsign", false).unwrap();
        Self {
            dir,
            home,
            repo,
            step: 0,
        }
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    fn write(&self, path: &str, text: &str) {
        let full = self.root().join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, text).unwrap();
    }

    fn remove(&self, path: &str) {
        std::fs::remove_file(self.root().join(path)).unwrap();
    }

    fn checkout(&self, commit: Oid) {
        let obj = self.repo.find_commit(commit).unwrap().into_object();
        self.repo
            .checkout_tree(&obj, Some(git2::build::CheckoutBuilder::new().force()))
            .unwrap();
        self.repo.set_head_detached(commit).unwrap();
    }

    fn commit(&mut self, parents: &[Oid], message: &str) -> Oid {
        self.step += 60;
        let mut index = self.repo.index().unwrap();
        index
            .add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)
            .unwrap();
        index.write().unwrap();
        let tree = self.repo.find_tree(index.write_tree().unwrap()).unwrap();
        let sig = Signature::new(
            "Fixture",
            "fixture@example.invalid",
            &git2::Time::new(FIXTURE_TIME + self.step, 0),
        )
        .unwrap();
        let parent_commits: Vec<_> = parents
            .iter()
            .map(|p| self.repo.find_commit(*p).unwrap())
            .collect();
        let refs: Vec<&_> = parent_commits.iter().collect();
        self.repo
            .commit(None, &sig, &sig, message, &tree, &refs)
            .unwrap()
    }

    fn commit_remove(&mut self, parents: &[Oid], remove_path: &str, message: &str) -> Oid {
        self.step += 60;
        self.remove(remove_path);
        let mut index = self.repo.index().unwrap();
        index.remove_path(Path::new(remove_path)).unwrap();
        index.write().unwrap();
        let tree = self.repo.find_tree(index.write_tree().unwrap()).unwrap();
        let sig = Signature::new(
            "Fixture",
            "fixture@example.invalid",
            &git2::Time::new(FIXTURE_TIME + self.step, 0),
        )
        .unwrap();
        let parent_commits: Vec<_> = parents
            .iter()
            .map(|p| self.repo.find_commit(*p).unwrap())
            .collect();
        let refs: Vec<&_> = parent_commits.iter().collect();
        self.repo
            .commit(None, &sig, &sig, message, &tree, &refs)
            .unwrap()
    }

    fn branch(&self, name: &str, at: Oid) {
        self.repo
            .reference(&format!("refs/heads/{name}"), at, true, "fixture")
            .unwrap();
    }

    fn record_claim(&self, task: &str, branch: &str, target: &str, base: Oid) {
        let payload = serde_json::json!({
            "version": 1,
            "task": task,
            "branch": branch,
            "target": target,
            "base": {
                "source": format!("refs/heads/{target}"),
                "revision": base.to_string(),
                "pins": []
            }
        })
        .to_string();
        let target_obj = self.repo.find_commit(base).unwrap().into_object();
        let sig = Signature::new(
            "CodeFlow",
            "codeflow@localhost",
            &git2::Time::new(FIXTURE_TIME, 0),
        )
        .unwrap();
        let tag_oid = self
            .repo
            .tag_annotation_create(branch, &target_obj, &sig, &payload)
            .unwrap();
        self.repo
            .reference(
                &format!("refs/codeflow/claims/{branch}"),
                tag_oid,
                true,
                "fixture claim",
            )
            .unwrap();
    }

    fn main_at(&self, at: Oid) {
        self.branch("main", at);
        self.repo.set_head("refs/heads/main").unwrap();
        self.repo
            .checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
            .unwrap();
    }

    fn export(&self) -> Board {
        let options = Options {
            offline: true,
            as_of: None,
            codeflow_version: "0.0.0-fixture".to_string(),
            codeflow_source: "0".repeat(40),
            home: Some(self.home.path().to_path_buf()),
            at: None,
        };
        export::collect_with(self.root(), &options, None, "2026-12-26T00:00:00Z").unwrap()
    }

    fn task_view(&self, id: &str) -> RecordView {
        let path = format!("project-management/tasks/{id}.md");
        let text = std::fs::read_to_string(self.root().join(&path)).unwrap();
        RecordView::parse(RecordKind::Task, &path, &text).unwrap()
    }
}

fn task_record(id: &str, status: &str, epic: Option<&str>, target: &str, closeout: &str) -> String {
    let (epic_id, reason) = match epic {
        Some(epic) => (epic.to_string(), "null".to_string()),
        None => ("null".to_string(), "\"fixture\"".to_string()),
    };
    let n = id.trim_start_matches("TSK-").parse::<u64>().unwrap_or(0);
    format!(
        "---\nid: {id}\nuid: 00000000-0000-4000-8000-{n:012}\nepic_id: {epic_id}\nstandalone_reason: {reason}\ntitle: \"Fixture {id}\"\nstatus: {status}\nwork_type: feat\nspecs: []\ndepends_on: []\nintegration_target: \"{target}\"\nexternal_refs: []\ncreated: 2026-12-20\n---\n\n# {id}: Fixture\n\n## Acceptance Criteria\n\n- AC-1 (must) behavior holds.\n\n## Closeout\n\n{closeout}\n"
    )
}

fn epic_record(id: &str) -> String {
    let n = id.trim_start_matches("EPC-").parse::<u64>().unwrap_or(0);
    format!(
        "---\nid: {id}\nuid: 00000000-0000-4000-9000-{n:012}\ntitle: \"Fixture {id}\"\nstatus: in_progress\nwork_type: feat\nspecs: []\ncreated: 2026-12-20\n---\n\n# {id}: Fixture\n\n## Acceptance Criteria\n\n- AC-1 (must) epic outcome.\n\n## Closeout\n\n"
    )
}

fn acceptance(reviewed: Oid) -> String {
    format!(
        "```yaml\nacceptance:\n  reviewed: {reviewed}\n  review: session:fixture@sha256:00\n  criteria:\n    AC-1: verified | fixture check\n  journey: none | no journey criterion\n  not_verified: none\n  follow_ups: none: nothing left\n  verdict: approved\n```"
    )
}

fn green_checks(pr_head: Oid) -> ClosureChecks {
    ClosureChecks {
        check: "codeflow gates".into(),
        landing_green: Ok(Some(())),
        request: Some(ClosureRequest {
            head: pr_head.to_string(),
            body: String::new(),
            reviews_heading: "Reviews".into(),
            green: Ok(()),
            approvals: vec![ClosureApproval {
                commit: pr_head.to_string(),
                reviewer: "peer".into(),
            }],
            changes_requested: false,
        }),
    }
}

fn board_task<'a>(board: &'a Board, id: &str) -> &'a codeflow_core::board::doc::TaskView {
    board
        .tasks
        .iter()
        .find(|t| t.id == id)
        .unwrap_or_else(|| panic!("{id} missing from board"))
}

fn setup_base(fx: &mut Fixture, epic: Option<&str>, target: &str) -> Oid {
    fx.write("README.md", "fixture\n");
    fx.write(".codeflow/policy.json", "{}\n");
    if let Some(epc) = epic {
        fx.write(
            &format!("project-management/epics/{epc}.md"),
            &epic_record(epc),
        );
    }
    fx.write(
        "project-management/tasks/TSK-101.md",
        &task_record("TSK-101", "todo", epic, target, ""),
    );
    fx.write(
        "project-management/tasks/TSK-102.md",
        &task_record("TSK-102", "todo", epic, target, ""),
    );
    let base = fx.commit(&[], "chore: start");
    fx.main_at(base);
    base
}

// ===========================================================================
// Regression tests (each must fail RED without the repair, pass GREEN after)
// ===========================================================================

#[test]
fn joined_batch_merge_records_only_branch_tip_is_not_done() {
    let mut fx = Fixture::new();
    let base = setup_base(&mut fx, None, "main");

    // Task A: branch changes only its own record.
    fx.checkout(base);
    fx.write(
        "project-management/tasks/TSK-101.md",
        &task_record("TSK-101", "complete", None, "main", "notes only"),
    );
    let a_head = fx.commit(&[base], "docs(records): notes for A (TSK-101)");
    fx.branch("task/TSK-101-a", a_head);
    fx.record_claim("TSK-101", "task/TSK-101-a", "main", base);

    // Task B: branch changes a product file.
    fx.checkout(base);
    fx.write("src/b.rs", "pub fn b() {}\n");
    fx.write(
        "project-management/tasks/TSK-102.md",
        &task_record("TSK-102", "complete", None, "main", ""),
    );
    let b_head = fx.commit(&[base], "feat(b): real product work (TSK-102)");
    fx.branch("task/TSK-102-b", b_head);

    // Joined batch merge on main bringing both A and B.
    fx.checkout(base);
    fx.write(
        "project-management/tasks/TSK-101.md",
        &task_record("TSK-101", "complete", None, "main", "notes only"),
    );
    let batch_a = fx.commit(&[base, a_head], "Merge branch 'task/TSK-101-a' into batch");
    fx.write("src/b.rs", "pub fn b() {}\n");
    fx.write(
        "project-management/tasks/TSK-102.md",
        &task_record("TSK-102", "complete", None, "main", ""),
    );
    let batch_ab = fx.commit(
        &[batch_a, b_head],
        "Merge branch 'task/TSK-102-b' into batch",
    );
    let joined_merge = fx.commit(
        &[base, batch_ab],
        "Merge pull request #10 from owner/batch/land-ab",
    );
    fx.main_at(joined_merge);

    let board = fx.export();
    let task_a = board_task(&board, "TSK-101");
    let task_b = board_task(&board, "TSK-102");
    assert_eq!(task_b.on_main.value, OnMainValue::Proven);
    assert_eq!(task_b.state.as_ref().unwrap().value, State::Done);

    assert_eq!(
        task_a.on_main.value,
        OnMainValue::NotFound,
        "records-only branch tip must not be proven via B's files: {:?}",
        task_a.facts.merge_on_main
    );
    assert!(task_a.not_proven);
    assert_eq!(task_a.state.as_ref().unwrap().value, State::ToDo);
    assert_eq!(
        task_a.facts.merge_on_main.missing.as_ref().map(|r| r.key),
        Some(ReasonKey::RecordsMerge)
    );
}

#[test]
fn joined_batch_merge_records_only_reviewed_commit_is_not_done() {
    let mut fx = Fixture::new();
    let base = setup_base(&mut fx, None, "main");

    // Task A: changes only its own record, names that commit as reviewed,
    // and deletes its branch after the joined merge (so only ReviewedCommit applies).
    fx.checkout(base);
    fx.write(
        "project-management/tasks/TSK-101.md",
        &task_record("TSK-101", "todo", None, "main", "notes only"),
    );
    let a_reviewed = fx.commit(&[base], "docs(records): notes for A (TSK-101)");
    fx.write(
        "project-management/tasks/TSK-101.md",
        &task_record("TSK-101", "complete", None, "main", &acceptance(a_reviewed)),
    );
    let a_head = fx.commit(&[a_reviewed], "docs(records): acceptance for A");

    fx.checkout(base);
    fx.write("src/b.rs", "pub fn b() {}\n");
    fx.write(
        "project-management/tasks/TSK-102.md",
        &task_record("TSK-102", "complete", None, "main", ""),
    );
    let b_head = fx.commit(&[base], "feat(b): real product work (TSK-102)");

    fx.checkout(base);
    fx.write(
        "project-management/tasks/TSK-101.md",
        &task_record("TSK-101", "complete", None, "main", &acceptance(a_reviewed)),
    );
    let batch_a = fx.commit(&[base, a_head], "Merge branch 'task/TSK-101-a' into batch");
    fx.write("src/b.rs", "pub fn b() {}\n");
    fx.write(
        "project-management/tasks/TSK-102.md",
        &task_record("TSK-102", "complete", None, "main", ""),
    );
    let batch_ab = fx.commit(
        &[batch_a, b_head],
        "Merge branch 'task/TSK-102-b' into batch",
    );
    let joined_merge = fx.commit(
        &[base, batch_ab],
        "Merge pull request #11 from owner/batch/land-ab",
    );
    fx.main_at(joined_merge);

    let board = fx.export();
    let task_a = board_task(&board, "TSK-101");
    assert_eq!(
        task_a.on_main.value,
        OnMainValue::NotFound,
        "records-only reviewed commit must not be proven via B's files: {:?}",
        task_a.facts.merge_on_main
    );
    assert!(task_a.not_proven);
    assert_eq!(task_a.state.as_ref().unwrap().value, State::ToDo);
    assert_eq!(
        task_a.facts.merge_on_main.missing.as_ref().map(|r| r.key),
        Some(ReasonKey::RecordsMerge)
    );
}

#[test]
fn line_tip_that_is_a_merge_of_the_line_is_not_done() {
    // Task A changes only its record, then merges the integration line (which
    // already holds B's product file) into A's branch so A's tip IS a merge
    // commit whose first-parent diff includes B's src/b.rs.
    let mut fx = Fixture::new();
    let line = "integration/EPC-001-joined";
    let base = setup_base(&mut fx, Some("EPC-001"), line);
    fx.branch(line, base);

    // Task A edits only its own record.
    fx.checkout(base);
    fx.write(
        "project-management/tasks/TSK-101.md",
        &task_record("TSK-101", "complete", Some("EPC-001"), line, "notes only"),
    );
    let a_notes = fx.commit(&[base], "docs(records): notes for A (TSK-101)");

    // Task B lands product work on the integration line.
    fx.checkout(base);
    fx.write("src/b.rs", "pub fn b() {}\n");
    fx.write(
        "project-management/tasks/TSK-102.md",
        &task_record("TSK-102", "complete", Some("EPC-001"), line, ""),
    );
    let b_head = fx.commit(&[base], "feat(b): real product work (TSK-102)");
    let line_b = fx.commit(
        &[base, b_head],
        "Merge branch 'task/TSK-102-b' into integration/EPC-001-joined",
    );

    // Task A syncs the integration line into task/TSK-101-a: the tip of
    // task/TSK-101-a is now a merge commit [a_notes, line_b] whose diff
    // against a_notes contains src/b.rs (B's file, not A's).
    fx.checkout(a_notes);
    fx.write("src/b.rs", "pub fn b() {}\n");
    fx.write(
        "project-management/tasks/TSK-102.md",
        &task_record("TSK-102", "complete", Some("EPC-001"), line, ""),
    );
    let a_tip_merge = fx.commit(
        &[a_notes, line_b],
        "Merge branch 'integration/EPC-001-joined' into task/TSK-101-a",
    );
    fx.branch("task/TSK-101-a", a_tip_merge);

    // Merge A into the line, then merge the line into main.
    let line_ba = fx.commit(
        &[line_b, a_tip_merge],
        "Merge branch 'task/TSK-101-a' into integration/EPC-001-joined",
    );
    fx.branch(line, line_ba);
    let main_tip = fx.commit(
        &[base, line_ba],
        "Merge pull request #22 from owner/integration/EPC-001-joined",
    );
    fx.main_at(main_tip);

    let board = fx.export();
    let task_a = board_task(&board, "TSK-101");
    let task_b = board_task(&board, "TSK-102");
    assert_eq!(task_b.on_main.value, OnMainValue::Proven);
    assert_eq!(
        task_a.on_main.value,
        OnMainValue::NotFound,
        "a branch tip that is a merge of the line must not inherit B's files: {:?}",
        task_a.facts.merge_on_main
    );
    assert!(task_a.not_proven);
    assert_eq!(task_a.state.as_ref().unwrap().value, State::ToDo);
    assert_eq!(
        task_a.facts.merge_on_main.missing.as_ref().map(|r| r.key),
        Some(ReasonKey::RecordsMerge)
    );
}

#[test]
fn status_closures_rejects_records_only_a_in_joined_merge() {
    let mut fx = Fixture::new();
    let base = setup_base(&mut fx, None, "main");

    // A changes only under project-management/ and records acceptance naming a_reviewed.
    fx.checkout(base);
    fx.write("project-management/notes-a.md", "notes only\n");
    let a_reviewed = fx.commit(&[base], "docs(records): notes for A (TSK-101)");
    fx.write(
        "project-management/tasks/TSK-101.md",
        &task_record("TSK-101", "todo", None, "main", &acceptance(a_reviewed)),
    );
    let a_head = fx.commit(&[a_reviewed], "docs(records): acceptance for A");

    fx.checkout(base);
    fx.write("src/b.rs", "pub fn b() {}\n");
    fx.write(
        "project-management/tasks/TSK-102.md",
        &task_record("TSK-102", "complete", None, "main", ""),
    );
    let b_head = fx.commit(&[base], "feat(b): real product work (TSK-102)");

    fx.checkout(base);
    fx.write("project-management/notes-a.md", "notes only\n");
    fx.write(
        "project-management/tasks/TSK-101.md",
        &task_record("TSK-101", "todo", None, "main", &acceptance(a_reviewed)),
    );
    let batch_a = fx.commit(&[base, a_head], "Merge branch 'task/TSK-101-a' into batch");
    fx.write("src/b.rs", "pub fn b() {}\n");
    fx.write(
        "project-management/tasks/TSK-102.md",
        &task_record("TSK-102", "complete", None, "main", ""),
    );
    let batch_ab = fx.commit(
        &[batch_a, b_head],
        "Merge branch 'task/TSK-102-b' into batch",
    );
    let joined_merge = fx.commit(
        &[base, batch_ab],
        "Merge pull request #12 from owner/batch/land-ab",
    );
    fx.main_at(joined_merge);

    let a_view = fx.task_view("TSK-101");
    let assessment = TaskClosures::on_line(&fx.repo, joined_merge)
        .assess(&a_view, &|_| Ok(green_checks(batch_ab)));
    assert!(
        !matches!(assessment, Closure::Closed(_) | Closure::LandedOnLine(_)),
        "status --closures (TaskClosures) accepted records-only A via B's files: {assessment:?}"
    );
}

#[test]
fn integration_line_a_then_b_board_export_rejects_records_only_a() {
    let mut fx = Fixture::new();
    let line = "integration/EPC-001-joined";
    let base = setup_base(&mut fx, Some("EPC-001"), line);
    fx.branch(line, base);

    fx.checkout(base);
    fx.write(
        "project-management/tasks/TSK-101.md",
        &task_record("TSK-101", "todo", Some("EPC-001"), line, "notes only"),
    );
    let a_reviewed = fx.commit(&[base], "docs(records): notes for A (TSK-101)");
    fx.write(
        "project-management/tasks/TSK-101.md",
        &task_record(
            "TSK-101",
            "complete",
            Some("EPC-001"),
            line,
            &acceptance(a_reviewed),
        ),
    );
    let a_head = fx.commit(&[a_reviewed], "docs(records): record acceptance for A");
    fx.branch("task/TSK-101-a", a_head);
    let line_a = fx.commit(
        &[base, a_head],
        "Merge branch 'task/TSK-101-a' into integration/EPC-001-joined",
    );

    fx.checkout(line_a);
    fx.write("src/b.rs", "pub fn b() {}\n");
    fx.write(
        "project-management/tasks/TSK-102.md",
        &task_record("TSK-102", "complete", Some("EPC-001"), line, ""),
    );
    let b_head = fx.commit(&[line_a], "feat(b): real product work (TSK-102)");
    fx.branch("task/TSK-102-b", b_head);
    let line_ab = fx.commit(
        &[line_a, b_head],
        "Merge branch 'task/TSK-102-b' into integration/EPC-001-joined",
    );
    fx.branch(line, line_ab);

    let main_tip = fx.commit(
        &[base, line_ab],
        "Merge pull request #20 from owner/integration/EPC-001-joined",
    );
    fx.main_at(main_tip);

    let board = fx.export();
    let task_a = board_task(&board, "TSK-101");
    let task_b = board_task(&board, "TSK-102");
    assert_eq!(task_b.on_main.value, OnMainValue::Proven);
    assert_eq!(task_a.on_main.value, OnMainValue::NotFound);
    assert!(task_a.not_proven);
    assert_eq!(
        task_a.facts.merge_on_main.missing.as_ref().map(|r| r.key),
        Some(ReasonKey::RecordsMerge)
    );
}

#[test]
fn integration_line_b_then_a_board_and_work_settle_reject_records_only_a() {
    let mut fx = Fixture::new();
    let line = "integration/EPC-001-joined";
    let base = setup_base(&mut fx, Some("EPC-001"), line);
    fx.branch(line, base);

    // Task B lands product work on the line first.
    fx.checkout(base);
    fx.write("src/b.rs", "pub fn b() {}\n");
    fx.write(
        "project-management/tasks/TSK-102.md",
        &task_record("TSK-102", "complete", Some("EPC-001"), line, ""),
    );
    let b_head = fx.commit(&[base], "feat(b): real product work (TSK-102)");
    fx.branch("task/TSK-102-b", b_head);
    let line_b = fx.commit(
        &[base, b_head],
        "Merge branch 'task/TSK-102-b' into integration/EPC-001-joined",
    );

    // Task A branches from the line AFTER B and changes only its own record.
    fx.checkout(line_b);
    fx.write(
        "project-management/tasks/TSK-101.md",
        &task_record("TSK-101", "todo", Some("EPC-001"), line, "notes only"),
    );
    let a_reviewed = fx.commit(&[line_b], "docs(records): notes for A (TSK-101)");
    fx.write(
        "project-management/tasks/TSK-101.md",
        &task_record(
            "TSK-101",
            "todo",
            Some("EPC-001"),
            line,
            &acceptance(a_reviewed),
        ),
    );
    let a_head = fx.commit(&[a_reviewed], "docs(records): record acceptance for A");
    fx.branch("task/TSK-101-a", a_head);
    let line_ba = fx.commit(
        &[line_b, a_head],
        "Merge branch 'task/TSK-101-a' into integration/EPC-001-joined",
    );
    fx.branch(line, line_ba);

    let main_tip = fx.commit(
        &[base, line_ba],
        "Merge pull request #21 from owner/integration/EPC-001-joined",
    );
    fx.main_at(main_tip);

    // Board export: A is not proven (RecordsMerge), B is done.
    let board = fx.export();
    let task_a = board_task(&board, "TSK-101");
    let task_b = board_task(&board, "TSK-102");
    assert_eq!(task_b.on_main.value, OnMainValue::Proven);
    assert_eq!(
        task_a.on_main.value,
        OnMainValue::NotFound,
        "board export proved A on line (B then A): {:?}",
        task_a.facts.merge_on_main
    );
    assert_ne!(task_a.state.as_ref().unwrap().value, State::Done);

    // work settle: neither A nor EPC-001 may auto-close; A stays in `named` ("needs a look").
    let listing = record_match::list_at(&fx.repo, "main", main_tip, true).unwrap();
    assert!(
        !listing.to_close.iter().any(|e| e.id == "TSK-101"),
        "work settle auto-closed records-only A on line (B then A): {:?}",
        listing.to_close
    );
    assert!(
        !listing.to_close.iter().any(|e| e.id == "EPC-001"),
        "work settle tried to auto-close EPC-001 on line (B then A): {:?}",
        listing.to_close
    );
    let named_a = listing
        .named
        .iter()
        .find(|e| e.id == "TSK-101")
        .expect("A should be listed as needing a look");
    assert!(
        named_a
            .problem
            .as_deref()
            .is_some_and(|why| why.contains("changes only records")),
        "{named_a:?}"
    );
}

// ===========================================================================
// Joined squash & work release checks
// ===========================================================================

#[test]
fn joined_squash_and_work_release_reject_records_only_a() {
    let mut fx = Fixture::new();
    let base = setup_base(&mut fx, None, "main");

    fx.checkout(base);
    fx.write(
        "project-management/tasks/TSK-101.md",
        &task_record("TSK-101", "todo", None, "main", "notes only"),
    );
    let a_reviewed = fx.commit(&[base], "docs(records): notes for A (TSK-101)");
    fx.write(
        "project-management/tasks/TSK-101.md",
        &task_record("TSK-101", "todo", None, "main", &acceptance(a_reviewed)),
    );
    let a_head = fx.commit(&[a_reviewed], "docs(records): record acceptance for A");
    fx.branch("task/TSK-101-a", a_head);
    fx.record_claim("TSK-101", "task/TSK-101-a", "main", base);

    fx.checkout(base);
    fx.write("src/b.rs", "pub fn b() {}\n");
    let b_head = fx.commit(&[base], "feat(b): real product work (TSK-102)");
    fx.branch("task/TSK-102-b", b_head);

    fx.checkout(base);
    fx.write(
        "project-management/tasks/TSK-101.md",
        &task_record("TSK-101", "todo", None, "main", &acceptance(a_reviewed)),
    );
    fx.write("src/b.rs", "pub fn b() {}\n");
    fx.write(
        "project-management/tasks/TSK-102.md",
        &task_record("TSK-102", "complete", None, "main", ""),
    );
    let joined_squash = fx.commit(
        &[base],
        "feat(batch): land batch (TSK-101, TSK-102) (#11)\n\nTasks: TSK-101, TSK-102",
    );
    fx.main_at(joined_squash);

    let board = fx.export();
    let task_a = board_task(&board, "TSK-101");
    assert_ne!(task_a.on_main.value, OnMainValue::Proven);
    assert_ne!(task_a.state.as_ref().unwrap().value, State::Done);

    let a_view = fx.task_view("TSK-101");
    let assessment = TaskClosures::on_line(&fx.repo, joined_squash)
        .assess(&a_view, &|_| Ok(green_checks(a_head)));
    assert!(!matches!(
        assessment,
        Closure::Closed(_) | Closure::LandedOnLine(_)
    ));

    let listing = record_match::list_at(&fx.repo, "main", joined_squash, true).unwrap();
    assert!(!listing.to_close.iter().any(|e| e.id == "TSK-101"));

    let closeouts = status_verb::close_reviewed_tasks(fx.root(), None, None).unwrap();
    let a_close = closeouts
        .iter()
        .find(|c| c.id == "TSK-101")
        .expect("A evaluated");
    assert!(a_close.result.is_err());

    let released = work_release::release(fx.root(), "TSK-101", false);
    assert!(released.is_err());
}

// ===========================================================================
// Neighbour cases: true product A with B, A alone, A taken back later
// ===========================================================================

#[test]
fn true_product_task_a_landing_with_b_stays_done() {
    let mut fx = Fixture::new();
    let line = "integration/EPC-001-joined";
    let base = setup_base(&mut fx, Some("EPC-001"), line);
    fx.branch(line, base);

    // Task B lands product work on the line first.
    fx.checkout(base);
    fx.write("src/b.rs", "pub fn b() {}\n");
    fx.write(
        "project-management/tasks/TSK-102.md",
        &task_record("TSK-102", "complete", Some("EPC-001"), line, ""),
    );
    let b_head = fx.commit(&[base], "feat(b): real product work (TSK-102)");
    fx.branch("task/TSK-102-b", b_head);
    let line_b = fx.commit(
        &[base, b_head],
        "Merge branch 'task/TSK-102-b' into integration/EPC-001-joined",
    );

    // Task A branches after B, changes a real product file `src/a.rs`, adds a
    // records-only closeout commit, and even syncs the line before merging.
    fx.checkout(line_b);
    fx.write("src/a.rs", "pub fn a() {}\n");
    let a_reviewed = fx.commit(&[line_b], "feat(a): real product work (TSK-101)");
    fx.write(
        "project-management/tasks/TSK-101.md",
        &task_record(
            "TSK-101",
            "todo",
            Some("EPC-001"),
            line,
            &acceptance(a_reviewed),
        ),
    );
    let a_head = fx.commit(&[a_reviewed], "docs(records): acceptance for A");
    fx.branch("task/TSK-101-a", a_head);
    let line_ba = fx.commit(
        &[line_b, a_head],
        "Merge branch 'task/TSK-101-a' into integration/EPC-001-joined",
    );
    fx.branch(line, line_ba);

    let main_tip = fx.commit(
        &[base, line_ba],
        "Merge pull request #30 from owner/integration/EPC-001-joined",
    );
    fx.main_at(main_tip);

    // Board export: BOTH A and B are proven and done.
    let board = fx.export();
    assert_eq!(
        board_task(&board, "TSK-101").on_main.value,
        OnMainValue::Proven
    );
    assert_eq!(
        board_task(&board, "TSK-101").state.as_ref().unwrap().value,
        State::Done
    );
    assert_eq!(
        board_task(&board, "TSK-102").on_main.value,
        OnMainValue::Proven
    );
    assert_eq!(
        board_task(&board, "TSK-102").state.as_ref().unwrap().value,
        State::Done
    );

    // work settle: A closes cleanly because its own product file landed.
    let listing = record_match::list_at(&fx.repo, "main", main_tip, true).unwrap();
    assert!(
        listing.to_close.iter().any(|e| e.id == "TSK-101"),
        "real product task A landing after B on a line must close: {listing:?}"
    );
}

#[test]
fn true_product_task_a_with_line_sync_merge_tip_stays_done_via_branch_tip() {
    // Octopus/batch merge with no subject match for A: A changed src/a.rs,
    // added a closeout commit, then synced the line; walking first-parent
    // skipping merges must still find src/a.rs and mark A done.
    let mut fx = Fixture::new();
    let base = setup_base(&mut fx, None, "main");

    fx.checkout(base);
    fx.write("src/a.rs", "pub fn a() {}\n");
    let a_work = fx.commit(&[base], "feat(a): real work");
    fx.write(
        "project-management/tasks/TSK-101.md",
        &task_record("TSK-101", "complete", None, "main", &acceptance(a_work)),
    );
    let a_closeout = fx.commit(&[a_work], "docs(records): closeout for A");

    fx.checkout(base);
    fx.write("src/b.rs", "pub fn b() {}\n");
    let b_work = fx.commit(&[base], "feat(b): other work");

    // A syncs B's branch into A so A's branch tip is a merge commit.
    fx.checkout(a_closeout);
    fx.write("src/b.rs", "pub fn b() {}\n");
    let a_tip = fx.commit(
        &[a_closeout, b_work],
        "Merge branch 'other' into task/TSK-101-a",
    );
    fx.branch("task/TSK-101-a", a_tip);

    let main_tip = fx.commit(&[base, a_tip], "Merge pull request #31 from owner/batch/ab");
    fx.main_at(main_tip);

    let board = fx.export();
    let task_a = board_task(&board, "TSK-101");
    assert_eq!(task_a.on_main.value, OnMainValue::Proven);
    assert_eq!(task_a.state.as_ref().unwrap().value, State::Done);
}

#[test]
fn true_product_task_a_alone_stays_done() {
    let mut fx = Fixture::new();
    let base = setup_base(&mut fx, None, "main");

    fx.checkout(base);
    fx.write("src/a.rs", "pub fn a() {}\n");
    let a_reviewed = fx.commit(&[base], "feat(a): real product work (TSK-101)");
    fx.write(
        "project-management/tasks/TSK-101.md",
        &task_record("TSK-101", "todo", None, "main", &acceptance(a_reviewed)),
    );
    let a_head = fx.commit(&[a_reviewed], "docs(records): acceptance for A");
    fx.branch("task/TSK-101-a", a_head);
    let main_tip = fx.commit(
        &[base, a_head],
        "Merge pull request #32 from owner/task/TSK-101-a",
    );
    fx.main_at(main_tip);

    let board = fx.export();
    assert_eq!(
        board_task(&board, "TSK-101").on_main.value,
        OnMainValue::Proven
    );
    assert_eq!(
        board_task(&board, "TSK-101").state.as_ref().unwrap().value,
        State::Done
    );

    let listing = record_match::list_at(&fx.repo, "main", main_tip, true).unwrap();
    assert!(listing.to_close.iter().any(|e| e.id == "TSK-101"));
}

#[test]
fn true_product_task_a_taken_back_later_is_not_done() {
    let mut fx = Fixture::new();
    let line = "integration/EPC-001-joined";
    let base = setup_base(&mut fx, Some("EPC-001"), line);
    fx.branch(line, base);

    fx.checkout(base);
    fx.write("src/b.rs", "pub fn b() {}\n");
    fx.write(
        "project-management/tasks/TSK-102.md",
        &task_record("TSK-102", "complete", Some("EPC-001"), line, ""),
    );
    let b_head = fx.commit(&[base], "feat(b): real product work (TSK-102)");
    let line_b = fx.commit(
        &[base, b_head],
        "Merge branch 'task/TSK-102-b' into integration/EPC-001-joined",
    );

    fx.checkout(line_b);
    fx.write("src/a.rs", "pub fn a() {}\n");
    let a_reviewed = fx.commit(&[line_b], "feat(a): real product work (TSK-101)");
    fx.write(
        "project-management/tasks/TSK-101.md",
        &task_record(
            "TSK-101",
            "todo",
            Some("EPC-001"),
            line,
            &acceptance(a_reviewed),
        ),
    );
    let a_head = fx.commit(&[a_reviewed], "docs(records): acceptance for A");
    let line_ba = fx.commit(
        &[line_b, a_head],
        "Merge branch 'task/TSK-101-a' into integration/EPC-001-joined",
    );
    let merged = fx.commit(
        &[base, line_ba],
        "Merge pull request #33 from owner/integration/EPC-001-joined",
    );

    // Later, A's work is taken back on main (`src/a.rs` removed and commit reverted).
    fx.checkout(merged);
    let reverted = fx.commit_remove(
        &[merged],
        "src/a.rs",
        &format!(
            "Revert \"feat(a): real product work (TSK-101)\"\n\nThis reverts commit {a_reviewed}."
        ),
    );
    fx.main_at(reverted);

    let board = fx.export();
    let task_a = board_task(&board, "TSK-101");
    assert_eq!(task_a.on_main.value, OnMainValue::NotFound);
    assert_ne!(task_a.state.as_ref().unwrap().value, State::Done);

    let listing = record_match::list_at(&fx.repo, "main", reverted, true).unwrap();
    assert!(
        !listing.to_close.iter().any(|e| e.id == "TSK-101"),
        "reverted A must not auto-close: {:?}",
        listing.to_close
    );
}

// ===========================================================================
// Pieces 1, 2 & fifth place: own_work on batch merge, landing_notes before
// commit, and merge_subject / host_pr when a records-only task branch merged
// another branch's product files.
// ===========================================================================

#[test]
fn work_settle_refuses_batch_merge_as_reviewed_commit_for_records_only_a() {
    // Piece 1 (`record_match.rs:1135`): open TSK-101 names the batch merge M
    // as `reviewed`. M merges TSK-101's records-only branch (which has a
    // commit naming TSK-101) together with TSK-102's product branch (`src/b.rs`).
    let mut fx = Fixture::new();
    let base = setup_base(&mut fx, None, "main");

    // Task A branch: changes only project-management/, names TSK-101 in message.
    fx.checkout(base);
    fx.write("project-management/notes-a.md", "notes only\n");
    let a_head = fx.commit(&[base], "docs(plan): notes (TSK-101)");

    // Task B branch: changes product file src/b.rs.
    fx.checkout(base);
    fx.write("src/b.rs", "pub fn b() {}\n");
    let b_head = fx.commit(&[base], "feat(b): product code (TSK-102)");

    // Batch merge M on main bringing both A and B in one octopus merge commit.
    fx.checkout(base);
    fx.write("project-management/notes-a.md", "notes only\n");
    fx.write("src/b.rs", "pub fn b() {}\n");
    let batch_merge = fx.commit(
        &[base, a_head, b_head],
        "Merge branches 'task/TSK-101-a' and 'task/TSK-102-b'",
    );

    // Later records commit on main sets TSK-101's acceptance block `reviewed: M`.
    fx.checkout(batch_merge);
    fx.write(
        "project-management/tasks/TSK-101.md",
        &task_record("TSK-101", "todo", None, "main", &acceptance(batch_merge)),
    );
    let main_tip = fx.commit(&[batch_merge], "docs(records): point A at batch merge");
    fx.main_at(main_tip);

    let listing = record_match::list_at(&fx.repo, "main", main_tip, true).unwrap();
    assert!(
        !listing.to_close.iter().any(|e| e.id == "TSK-101"),
        "work settle must not close records-only A when reviewed points at batch merge M: {:?}",
        listing.to_close
    );
}

#[test]
fn landing_notes_does_not_name_records_only_branch_in_joined_merge() {
    // Piece 1 (`record_match.rs:2054` / `merged_evidence`): before a joined
    // merge is committed, `landing_notes` must not report a records-only
    // branch as having landed product work just because a sibling branch in
    // the same merge changed product files.
    let mut fx = Fixture::new();
    let base = setup_base(&mut fx, None, "main");

    // Task A branch: changes only its record.
    fx.checkout(base);
    fx.write("project-management/notes-a.md", "notes only\n");
    let a_head = fx.commit(&[base], "docs(plan): notes");

    // Task B branch: changes product file src/b.rs.
    fx.checkout(base);
    fx.write("src/b.rs", "pub fn b() {}\n");
    let b_head = fx.commit(&[base], "feat(b): product code");

    // Checkout main at base, stage the combined tree of both branches (as git
    // does during an in-progress octopus merge before the merge commit).
    fx.main_at(base);
    fx.write("project-management/notes-a.md", "notes only\n");
    fx.write("src/b.rs", "pub fn b() {}\n");
    let mut index = fx.repo.index().unwrap();
    index
        .add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)
        .unwrap();
    index.write().unwrap();

    let merge = record_match::Merge {
        heads: vec![a_head, b_head],
        names: vec!["task/TSK-101-a".into(), "task/TSK-102-b".into()],
    };
    let notes = record_match::landing_notes(fx.root(), &merge)
        .unwrap()
        .expect("merge into main produces landing notes");
    assert!(
        notes.iter().any(|line| line.starts_with("TSK-102:")),
        "real product branch TSK-102 must be named in landing notes: {notes:?}"
    );
    assert!(
        !notes.iter().any(|line| line.starts_with("TSK-101:")),
        "records-only branch TSK-101 must not be named via B's files: {notes:?}"
    );
}

#[test]
fn merge_subject_and_host_pr_reject_records_only_branch_that_merged_another_branch() {
    // Fifth place (`board/merge.rs` `record` + `board/online.rs` `apply_merge`):
    // task A's branch edits only records, merges B's product branch into A,
    // and then merges into main as `Merge pull request #40 from owner/task/TSK-101-a`.
    // A's own non-merge commits never touched any file outside project-management/.
    use codeflow_core::board::doc::TestResult;
    use codeflow_core::board::online::{BoardHost, HostAnswer, HostPr};

    struct PrHost(Oid, Oid);
    impl BoardHost for PrHost {
        fn read(&self, _: &Path, _: Option<&str>) -> Result<HostAnswer, String> {
            Ok(HostAnswer {
                host: "github.com".into(),
                repository: "owner/fixture".into(),
                pull_requests: vec![HostPr {
                    number: 40,
                    head_branch: "task/TSK-101-a".into(),
                    head_commit: self.1.to_string(),
                    draft: false,
                    merged: true,
                    merge_commit: Some(self.0.to_string()),
                    approved_commit: None,
                    approved_at: None,
                    head_checks: Some(TestResult::Passed),
                    head_checks_at: None,
                    head_checks_unknown: None,
                    created_at: None,
                    last_fix_at: Err("not read for a merged pull request".into()),
                }],
                main_checks: None,
                main_checks_unknown: None,
                full_test_check: None,
            })
        }
    }

    let mut fx = Fixture::new();
    let base = setup_base(&mut fx, None, "main");

    // Task A: edits only its record.
    fx.checkout(base);
    fx.write(
        "project-management/tasks/TSK-101.md",
        &task_record("TSK-101", "complete", None, "main", "notes only"),
    );
    let a_notes = fx.commit(&[base], "docs(records): notes for A");

    // Task B: edits product file src/b.rs.
    fx.checkout(base);
    fx.write("src/b.rs", "pub fn b() {}\n");
    let b_work = fx.commit(&[base], "feat(b): real product work (TSK-102)");

    // A merges B into A's branch, then lands on main under A's PR branch name.
    fx.checkout(a_notes);
    fx.write("src/b.rs", "pub fn b() {}\n");
    let a_merged_b = fx.commit(
        &[a_notes, b_work],
        "Merge branch 'task/TSK-102-b' into task/TSK-101-a",
    );
    let main_tip = fx.commit(
        &[base, a_merged_b],
        "Merge pull request #40 from owner/task/TSK-101-a",
    );
    fx.main_at(main_tip);

    // Offline board export (`MergeSubject` via `record`): A must NOT be proven.
    let board = fx.export();
    let task_a = board_task(&board, "TSK-101");
    assert_eq!(
        task_a.on_main.value,
        OnMainValue::NotFound,
        "merge_subject must not credit another branch's merged files to records-only A: {:?}",
        task_a.facts.merge_on_main
    );
    assert!(task_a.not_proven);
    assert_eq!(
        task_a.facts.merge_on_main.missing.as_ref().map(|r| r.key),
        Some(ReasonKey::RecordsMerge)
    );

    // Online board export (`HostPr` via `online::apply_merge`): same refusal.
    let options = Options {
        offline: false,
        as_of: None,
        codeflow_version: "0.0.0-fixture".to_string(),
        codeflow_source: "0".repeat(40),
        home: Some(fx.home.path().to_path_buf()),
        at: None,
    };
    let online = export::collect_with(
        fx.root(),
        &options,
        Some(&PrHost(main_tip, a_merged_b)),
        "2026-12-26T00:00:00Z",
    )
    .unwrap();
    let online_a = board_task(&online, "TSK-101");
    assert_eq!(
        online_a.on_main.value,
        OnMainValue::NotFound,
        "host_pr must not credit another branch's merged files to records-only A: {:?}",
        online_a.facts.merge_on_main
    );
    assert_eq!(
        online_a.facts.merge_on_main.missing.as_ref().map(|r| r.key),
        Some(ReasonKey::RecordsMerge)
    );
}

fn build_stacked_branch_fixture(
    a_has_product: bool,
    merge_subject: &str,
    a_status: &str,
) -> (Fixture, Oid, Oid) {
    let mut fx = Fixture::new();
    let base = setup_base(&mut fx, None, "main");

    // Commit B: product work naming TSK-102.
    fx.checkout(base);
    fx.write("src/b.rs", "pub fn b() {}\n");
    let b_work = fx.commit(&[base], "feat: b (TSK-102)");

    // Commit A stacked directly on B.
    fx.checkout(b_work);
    if a_has_product {
        fx.write("src/a.rs", "pub fn a() {}\n");
    }
    fx.write(
        "project-management/tasks/TSK-101.md",
        &task_record("TSK-101", a_status, None, "main", "notes for A"),
    );
    let a_reviewed = fx.commit(&[b_work], "docs(records): notes for A (TSK-101)");

    fx.write(
        "project-management/tasks/TSK-101.md",
        &task_record("TSK-101", a_status, None, "main", &acceptance(a_reviewed)),
    );
    let a_head = fx.commit(&[a_reviewed], "docs(records): acceptance for A (TSK-101)");

    // Main merges A's stacked branch.
    let main_tip = fx.commit(&[base, a_head], merge_subject);
    fx.main_at(main_tip);
    (fx, main_tip, a_head)
}

#[test]
fn stacked_branch_records_only_a_on_b_is_not_done_on_board_export() {
    let (fx, _, _) = build_stacked_branch_fixture(
        false,
        "Merge pull request #40 from owner/task/TSK-101-a",
        "complete",
    );
    let board = fx.export();
    let task_a = board_task(&board, "TSK-101");
    assert_eq!(
        task_a.on_main.value,
        OnMainValue::NotFound,
        "board export must not credit stacked B's product file to records-only A: {:?}",
        task_a.facts.merge_on_main
    );
    assert!(task_a.not_proven);
    assert_ne!(task_a.state.as_ref().map(|s| s.value), Some(State::Done));
    assert_eq!(
        task_a.facts.merge_on_main.missing.as_ref().map(|r| r.key),
        Some(ReasonKey::RecordsMerge)
    );
}

#[test]
fn stacked_branch_records_only_a_on_b_is_not_done_on_host_pr() {
    use codeflow_core::board::doc::TestResult;
    use codeflow_core::board::online::{BoardHost, HostAnswer, HostPr};

    struct StackedPrHost(Oid, Oid);
    impl BoardHost for StackedPrHost {
        fn read(&self, _: &Path, _: Option<&str>) -> Result<HostAnswer, String> {
            Ok(HostAnswer {
                host: "github.com".into(),
                repository: "owner/fixture".into(),
                pull_requests: vec![HostPr {
                    number: 40,
                    head_branch: "task/TSK-101-a".into(),
                    head_commit: self.1.to_string(),
                    draft: false,
                    merged: true,
                    merge_commit: Some(self.0.to_string()),
                    approved_commit: None,
                    approved_at: None,
                    head_checks: Some(TestResult::Passed),
                    head_checks_at: None,
                    head_checks_unknown: None,
                    created_at: None,
                    last_fix_at: Err("not read for a merged pull request".into()),
                }],
                main_checks: None,
                main_checks_unknown: None,
                full_test_check: None,
            })
        }
    }

    // Both when offline lookup already saw the PR merge subject (RecordsMerge)
    // and when only the host reports the merged PR branch.
    for merge_subject in [
        "Merge pull request #40 from owner/task/TSK-101-a",
        "Merge #40",
    ] {
        let (fx, main_tip, a_head) = build_stacked_branch_fixture(false, merge_subject, "complete");
        let options = Options {
            offline: false,
            as_of: None,
            codeflow_version: "0.0.0-fixture".to_string(),
            codeflow_source: "0".repeat(40),
            home: Some(fx.home.path().to_path_buf()),
            at: None,
        };
        let online = export::collect_with(
            fx.root(),
            &options,
            Some(&StackedPrHost(main_tip, a_head)),
            "2026-12-26T00:00:00Z",
        )
        .unwrap();
        let task_a = board_task(&online, "TSK-101");
        assert_eq!(
            task_a.on_main.value,
            OnMainValue::NotFound,
            "host_pr ({merge_subject}) must not credit stacked B's file to records-only A: {:?}",
            task_a.facts.merge_on_main
        );
        assert_ne!(task_a.state.as_ref().map(|s| s.value), Some(State::Done));
        assert_eq!(
            task_a.facts.merge_on_main.missing.as_ref().map(|r| r.key),
            Some(ReasonKey::RecordsMerge)
        );
    }
}

#[test]
fn stacked_branch_records_only_a_on_b_stays_open_in_status_closures() {
    let (fx, main_tip, a_head) = build_stacked_branch_fixture(
        false,
        "Merge pull request #40 from owner/task/TSK-101-a",
        "todo",
    );
    let a_view = fx.task_view("TSK-101");
    let assessment =
        TaskClosures::on_line(&fx.repo, main_tip).assess(&a_view, &|_| Ok(green_checks(a_head)));
    assert!(
        !matches!(assessment, Closure::Closed(_) | Closure::LandedOnLine(_)),
        "status --closures must not close records-only A stacked on B: {assessment:?}"
    );
}

#[test]
fn stacked_branch_true_product_a_on_b_stays_done() {
    use codeflow_core::board::doc::TestResult;
    use codeflow_core::board::online::{BoardHost, HostAnswer, HostPr};

    struct StackedPrHost(Oid, Oid);
    impl BoardHost for StackedPrHost {
        fn read(&self, _: &Path, _: Option<&str>) -> Result<HostAnswer, String> {
            Ok(HostAnswer {
                host: "github.com".into(),
                repository: "owner/fixture".into(),
                pull_requests: vec![HostPr {
                    number: 40,
                    head_branch: "task/TSK-101-a".into(),
                    head_commit: self.1.to_string(),
                    draft: false,
                    merged: true,
                    merge_commit: Some(self.0.to_string()),
                    approved_commit: None,
                    approved_at: None,
                    head_checks: Some(TestResult::Passed),
                    head_checks_at: None,
                    head_checks_unknown: None,
                    created_at: None,
                    last_fix_at: Err("not read for a merged pull request".into()),
                }],
                main_checks: None,
                main_checks_unknown: None,
                full_test_check: None,
            })
        }
    }

    let (fx, main_tip, a_head) = build_stacked_branch_fixture(
        true,
        "Merge pull request #40 from owner/task/TSK-101-a",
        "todo",
    );
    let board = fx.export();
    assert_eq!(
        board_task(&board, "TSK-101")
            .state
            .as_ref()
            .map(|s| s.value),
        Some(State::Done)
    );

    let options = Options {
        offline: false,
        as_of: None,
        codeflow_version: "0.0.0-fixture".to_string(),
        codeflow_source: "0".repeat(40),
        home: Some(fx.home.path().to_path_buf()),
        at: None,
    };
    let online = export::collect_with(
        fx.root(),
        &options,
        Some(&StackedPrHost(main_tip, a_head)),
        "2026-12-26T00:00:00Z",
    )
    .unwrap();
    assert_eq!(
        board_task(&online, "TSK-101")
            .state
            .as_ref()
            .map(|s| s.value),
        Some(State::Done)
    );

    let a_view = fx.task_view("TSK-101");
    let assessment =
        TaskClosures::on_line(&fx.repo, main_tip).assess(&a_view, &|_| Ok(green_checks(a_head)));
    assert!(
        matches!(assessment, Closure::Closed(_) | Closure::LandedOnLine(_)),
        "true product A stacked on B must stay closed: {assessment:?}"
    );
}
