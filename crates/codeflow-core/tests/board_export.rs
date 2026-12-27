//! `codeflow board export` on fixture repositories (TSK-1741, ADR-NNNN).
//!
//! Each test builds a small repository with libgit2, so no `git` process
//! and no network is involved. The cases are the ones the order of 25
//! December names, plus a branch with no commits of its own:
//!
//! - a record says complete and Git shows no merge
//! - a branch that moved after the review
//! - a full test on another commit than the head
//! - a shallow clone
//! - no host
//! - a squash merge
//! - a task number in a commit text that only mentions the task
//! - a damaged record
//! - the same repository read twice gives the same bytes
//! - a merge through an integration line
//! - a branch with no commits of its own
//!
//! "Two epics with the same place in the order" belongs to the goal record
//! (goal-record session): a delivery order is calculated from priority and
//! due date, and the same work id twice is refused with `duplicate_scope`.

use std::path::{Path, PathBuf};

use codeflow_core::board::doc::{self, Board, TestResult};
use codeflow_core::board::export::{self, Options};
use codeflow_core::board::model::{ReasonKey, State};
use codeflow_core::board::online::{BoardHost, HostAnswer, HostPr};
use git2::{Oid, Repository, Signature};

struct Fixture {
    dir: tempfile::TempDir,
    home: tempfile::TempDir,
    repo: Repository,
}

fn task_record(id: &str, status: &str, epic: Option<&str>, closeout: &str) -> String {
    let (epic_id, reason) = match epic {
        Some(epic) => (epic.to_string(), "null".to_string()),
        None => ("null".to_string(), "\"fixture\"".to_string()),
    };
    format!(
        "---\nid: {id}\nuid: 00000000-0000-4000-8000-{n:012}\nepic_id: {epic_id}\nstandalone_reason: {reason}\ntitle: \"Fixture {id}\"\nstatus: {status}\nwork_type: feat\nspecs: []\ndepends_on: []\nintegration_target: \"main\"\nexternal_refs: []\ncreated: 2026-12-20\n---\n\n# {id}: Fixture\n\n## Closeout\n\n{closeout}",
        n = id.trim_start_matches("TSK-").parse::<u64>().unwrap_or(0),
    )
}

/// A complete acceptance block that names `reviewed`.
fn acceptance(reviewed: &str) -> String {
    format!(
        "```yaml\nacceptance:\n  reviewed: {reviewed}\n  review: \"fixture review approved the whole unit\"\n  criteria:\n    AC-1: verified | fixture\n  journey: verified | fixture\n  not_verified: \"none\"\n  follow_ups: \"none\"\n  verdict: approved\n```\n"
    )
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let repo = Repository::init(dir.path()).unwrap();
        Self { dir, home, repo }
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    fn write(&self, path: &str, text: &str) {
        let full = self.root().join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, text).unwrap();
    }

    /// Commit the whole working tree with `parents` and `message`.
    fn commit(&self, parents: &[Oid], message: &str) -> Oid {
        let mut index = self.repo.index().unwrap();
        index
            .add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)
            .unwrap();
        index.write().unwrap();
        let tree = self.repo.find_tree(index.write_tree().unwrap()).unwrap();
        let sig = Signature::new(
            "Board fixture",
            "board@example.invalid",
            &git2::Time::new(1_766_000_000, 0),
        )
        .unwrap();
        let parents: Vec<_> = parents
            .iter()
            .map(|p| self.repo.find_commit(*p).unwrap())
            .collect();
        self.repo
            .commit(
                None,
                &sig,
                &sig,
                message,
                &tree,
                &parents.iter().collect::<Vec<_>>(),
            )
            .unwrap()
    }

    fn branch(&self, name: &str, at: Oid) {
        self.repo
            .reference(&format!("refs/heads/{name}"), at, true, "fixture")
            .unwrap();
    }

    /// Point `main` and HEAD at `at` and make the working tree match it.
    fn main_at(&self, at: Oid) {
        self.branch("main", at);
        self.repo.set_head("refs/heads/main").unwrap();
        self.repo
            .checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
            .unwrap();
    }

    fn options(&self) -> Options {
        Options {
            offline: true,
            as_of: None,
            codeflow_version: "0.0.0-fixture".to_string(),
            codeflow_source: "0".repeat(40),
            home: Some(self.home.path().to_path_buf()),
            at: None,
        }
    }

    fn export(&self) -> Board {
        export::collect_with(self.root(), &self.options(), None, "2026-12-26T00:00:00Z").unwrap()
    }

    /// `codeflow board export --at <commit>`.
    fn export_at(&self, at: &str) -> Result<Board, String> {
        let options = Options {
            at: Some(at.to_string()),
            ..self.options()
        };
        export::collect_with(self.root(), &options, None, "2026-12-26T00:00:00Z")
    }

    /// Record a local full test run of `revision`, as `codeflow test` does.
    fn full_run(&self, run: &str, revision: Oid, passed: bool) {
        let dir: PathBuf = export::gate_runs_dir(self.root(), self.home.path()).join(run);
        std::fs::create_dir_all(&dir).unwrap();
        let value = serde_json::json!({
            "schema_version": 2, "run_id": run, "revision": revision.to_string(),
            "mode": "full", "passed": passed, "complete": true, "outcomes": [],
        });
        std::fs::write(dir.join("run.json"), serde_json::to_vec(&value).unwrap()).unwrap();
    }
}

fn task<'a>(board: &'a Board, id: &str) -> &'a doc::TaskView {
    board
        .tasks
        .iter()
        .find(|t| t.id == id)
        .unwrap_or_else(|| panic!("{id} missing"))
}

fn state(board: &Board, id: &str) -> State {
    task(board, id).state.as_ref().unwrap().value
}

/// main: base, then the merges each test adds.
fn base(fx: &Fixture) -> Oid {
    fx.write("README.md", "fixture\n");
    fx.commit(&[], "chore: start")
}

#[test]
fn a_record_that_says_complete_without_a_merge_is_not_proven() {
    let fx = Fixture::new();
    let start = base(&fx);
    fx.write(
        "project-management/tasks/TSK-1.md",
        &task_record("TSK-1", "complete", None, ""),
    );
    let tip = fx.commit(&[start], "docs(records): mark TSK-1 complete");
    fx.main_at(tip);
    let board = fx.export();
    let t = task(&board, "TSK-1");
    assert!(t.not_proven);
    assert_eq!(state(&board, "TSK-1"), State::ToDo);
    assert_eq!(board.counts.not_proven, 1);
}

#[test]
fn a_task_number_that_a_commit_only_mentions_proves_nothing() {
    let fx = Fixture::new();
    let start = base(&fx);
    fx.write(
        "project-management/tasks/TSK-1.md",
        &task_record("TSK-1", "complete", None, ""),
    );
    let a = fx.commit(&[start], "fix(core): tracked separately under TSK-1 (#3)");
    let b = fx.commit(&[a], "docs: see (TSK-1) for the rest of it");
    fx.main_at(b);
    assert!(task(&fx.export(), "TSK-1").not_proven);
}

#[test]
fn a_squash_merge_proves_the_task_by_its_subject() {
    let fx = Fixture::new();
    let start = base(&fx);
    fx.write(
        "project-management/tasks/TSK-2.md",
        &task_record("TSK-2", "complete", None, ""),
    );
    let squash = fx.commit(&[start], "feat(core): add the thing (TSK-2) (#6)");
    fx.main_at(squash);
    let board = fx.export();
    let merge = task(&board, "TSK-2")
        .facts
        .merge_on_main
        .value
        .clone()
        .unwrap();
    assert_eq!(merge.commit, squash.to_string());
    assert_eq!(merge.pr, Some(6));
    assert_eq!(state(&board, "TSK-2"), State::Done);
}

#[test]
fn a_task_branch_merge_proves_the_task_and_a_merge_of_main_into_it_does_not() {
    let fx = Fixture::new();
    let start = base(&fx);
    fx.write(
        "project-management/tasks/TSK-3.md",
        &task_record("TSK-3", "complete", None, ""),
    );
    let records = fx.commit(&[start], "docs(records): add TSK-3");
    fx.write("src.txt", "work\n");
    let work = fx.commit(&[records], "feat: work");
    // main moves, then main is merged into the task branch: no proof
    fx.write("other.txt", "other\n");
    let moved = fx.commit(&[records], "chore: other");
    let synced = fx.commit(&[work, moved], "Merge branch 'main' into task/TSK-3-x");
    let landed = fx.commit(
        &[moved, synced],
        "Merge pull request #9 from owner/task/TSK-3-x",
    );
    fx.main_at(landed);
    let merge = task(&fx.export(), "TSK-3")
        .facts
        .merge_on_main
        .value
        .clone()
        .unwrap();
    assert_eq!(merge.commit, landed.to_string());
    assert_eq!(merge.pr, Some(9));
}

#[test]
fn a_merge_through_an_integration_line_is_found_after_the_line_is_gone() {
    let fx = Fixture::new();
    let start = base(&fx);
    fx.write(
        "project-management/tasks/TSK-4.md",
        &task_record("TSK-4", "complete", None, ""),
    );
    let records = fx.commit(&[start], "docs(records): add TSK-4");
    fx.write("src.txt", "work\n");
    let work = fx.commit(&[records], "feat: work");
    let line = fx.commit(
        &[records, work],
        "Merge branch 'task/TSK-4-x' into integration/EPC-001-line",
    );
    let landed = fx.commit(
        &[records, line],
        "Merge pull request #10 from owner/integration/EPC-001-line",
    );
    fx.main_at(landed);
    // the line branch never existed as a ref here: only the graph is read
    let merge = task(&fx.export(), "TSK-4")
        .facts
        .merge_on_main
        .value
        .clone()
        .unwrap();
    assert_eq!(merge.commit, landed.to_string());
    assert_eq!(serde_json::to_value(merge.found_by).unwrap(), "line_merge");
}

#[test]
fn a_shallow_clone_gives_unknown_never_not_proven() {
    let fx = Fixture::new();
    let start = base(&fx);
    fx.write(
        "project-management/tasks/TSK-5.md",
        &task_record("TSK-5", "complete", None, ""),
    );
    let tip = fx.commit(&[start], "docs(records): add TSK-5");
    fx.main_at(tip);
    // the boundary at `tip` hides `start`, as `git clone --depth 1` would
    std::fs::write(fx.repo.path().join("shallow"), format!("{tip}\n")).unwrap();
    let board = fx.export();
    assert!(board.repository.shallow);
    assert!(!task(&board, "TSK-5").not_proven);
    assert_eq!(state(&board, "TSK-5"), State::Unknown);
    assert_eq!(
        task(&board, "TSK-5")
            .facts
            .merge_on_main
            .missing
            .as_ref()
            .unwrap()
            .key,
        ReasonKey::ShallowHistory
    );
}

/// A task branch: a work commit, then a records-only closeout that names
/// the work commit as reviewed, then (when `moved_after_review`) one more
/// code change. Returns (main tip, work commit, branch head).
fn reviewed_branch(fx: &Fixture, id: &str, moved_after_review: bool) -> (Oid, Oid, Oid) {
    let start = base(fx);
    let path = format!("project-management/tasks/{id}.md");
    fx.write(&path, &task_record(id, "todo", None, ""));
    let main_tip = fx.commit(&[start], &format!("docs(records): add {id}"));
    fx.write("src.txt", "work\n");
    let work = fx.commit(&[main_tip], "feat: work");
    fx.write(
        &path,
        &task_record(id, "complete", None, &acceptance(&work.to_string())),
    );
    let mut head = fx.commit(&[work], &format!("docs(records): close {id}"));
    if moved_after_review {
        fx.write("src.txt", "more work after the review\n");
        head = fx.commit(&[head], "fix: change after the review");
    }
    fx.branch(&format!("task/{id}-x"), head);
    // main and the working tree go back to main_tip (checkout is forced)
    fx.main_at(main_tip);
    (main_tip, work, head)
}

#[test]
fn a_branch_that_moved_after_the_review_is_not_ready_and_needs_review() {
    let fx = Fixture::new();
    let (_, _, head) = reviewed_branch(&fx, "TSK-6", true);
    fx.full_run("run-1", head, true);
    let board = fx.export();
    let t = task(&board, "TSK-6");
    assert_eq!(serde_json::to_value(t.ready_to_merge.value).unwrap(), "no");
    assert!(t
        .ready_to_merge
        .reasons
        .iter()
        .any(|r| r.key == ReasonKey::ApprovalNotHead));
    assert_eq!(state(&board, "TSK-6"), State::NeedsReview);
}

#[test]
fn a_full_test_on_another_commit_than_the_head_does_not_count() {
    let fx = Fixture::new();
    let (_, work, _) = reviewed_branch(&fx, "TSK-7", true);
    // the run covers the work commit, and the branch changed code after it
    fx.full_run("run-1", work, true);
    let board = fx.export();
    let t = task(&board, "TSK-7");
    assert_eq!(
        t.facts.last_full_test.value.as_ref().unwrap().commit,
        work.to_string()
    );
    assert!(t
        .ready_to_merge
        .reasons
        .iter()
        .any(|r| r.key == ReasonKey::FullTestNotHead));
}

#[test]
fn a_review_and_a_full_test_under_a_records_only_closeout_make_it_ready() {
    let fx = Fixture::new();
    let (_, work, _) = reviewed_branch(&fx, "TSK-8", false);
    // reviewed = work, test = work, head = the closeout that changes only
    // the task's record: both cover the head
    fx.full_run("run-1", work, true);
    let board = fx.export();
    assert_eq!(
        serde_json::to_value(task(&board, "TSK-8").ready_to_merge.value).unwrap(),
        "yes"
    );
    assert_eq!(state(&board, "TSK-8"), State::ReadyToMerge);
    // the review's time is the commit that wrote it (the closeout); the
    // local run holds no time, so its time is null with the reason
    let facts = &task(&board, "TSK-8").facts;
    let approval = facts.approved_commit.value.as_ref().unwrap();
    assert_eq!(approval.time.value.as_deref(), Some("2025-12-17T19:33:20Z"));
    let run = facts.last_full_test.value.as_ref().unwrap();
    assert_eq!(run.time.missing.as_ref().unwrap().key, ReasonKey::NoTime);
}

/// A reviewed branch whose closeout changes, beside the task's own record,
/// `extra_path`. Returns the work commit.
fn closeout_with(fx: &Fixture, id: &str, extra_path: &str, extra_text: &str) -> Oid {
    let start = base(fx);
    let path = format!("project-management/tasks/{id}.md");
    fx.write(&path, &task_record(id, "todo", None, ""));
    let main_tip = fx.commit(&[start], &format!("docs(records): add {id}"));
    fx.write("src.txt", "work\n");
    let work = fx.commit(&[main_tip], "feat: work");
    fx.write(
        &path,
        &task_record(id, "complete", None, &acceptance(&work.to_string())),
    );
    fx.write(extra_path, extra_text);
    let head = fx.commit(&[work], &format!("docs(records): close {id}"));
    fx.branch(&format!("task/{id}-x"), head);
    fx.main_at(main_tip);
    work
}

#[test]
fn a_closeout_that_changes_another_record_or_file_is_not_covered() {
    for (extra_path, extra_text) in [
        // the record of another task
        (
            "project-management/tasks/TSK-99.md",
            task_record("TSK-99", "todo", None, ""),
        ),
        // one more file
        ("notes.txt", "one more file\n".to_string()),
    ] {
        let fx = Fixture::new();
        let work = closeout_with(&fx, "TSK-8", extra_path, &extra_text);
        fx.full_run("run-1", work, true);
        let board = fx.export();
        let t = task(&board, "TSK-8");
        assert_eq!(
            serde_json::to_value(t.ready_to_merge.value).unwrap(),
            "no",
            "{extra_path}"
        );
        let keys: Vec<_> = t.ready_to_merge.reasons.iter().map(|r| r.key).collect();
        assert!(
            keys.contains(&ReasonKey::ApprovalNotHead),
            "{extra_path}: {keys:?}"
        );
        assert!(
            keys.contains(&ReasonKey::FullTestNotHead),
            "{extra_path}: {keys:?}"
        );
    }
}

#[test]
fn a_reviewed_commit_that_reached_main_in_a_records_merge_is_done_with_its_own_reason() {
    let fx = Fixture::new();
    let start = base(&fx);
    let path = "project-management/tasks/TSK-11.md";
    fx.write(path, &task_record("TSK-11", "todo", None, ""));
    let main_tip = fx.commit(&[start], "docs(records): add TSK-11");
    // the work reaches main by a merge that names no task
    fx.write("src.txt", "work\n");
    let work = fx.commit(&[main_tip], "feat: work");
    let work_landed = fx.commit(
        &[main_tip, work],
        "Merge pull request #20 from owner/feature-x",
    );
    // the record names a records commit as reviewed; a records merge brings it
    fx.write(path, &task_record("TSK-11", "complete", None, ""));
    let records = fx.commit(&[work_landed], "docs(records): close TSK-11");
    fx.write(
        path,
        &task_record(
            "TSK-11",
            "complete",
            None,
            &acceptance(&records.to_string()),
        ),
    );
    let plan = fx.commit(&[records], "docs(records): name the reviewed commit");
    let records_landed = fx.commit(
        &[work_landed, plan],
        "Merge pull request #21 from owner/plan/records-x",
    );
    fx.main_at(records_landed);
    let board = fx.export();
    let t = task(&board, "TSK-11");
    let merge = t.facts.merge_on_main.value.clone().unwrap();
    assert_eq!(merge.commit, records_landed.to_string());
    assert_eq!(
        serde_json::to_value(merge.found_by).unwrap(),
        "reviewed_commit"
    );
    let calculated = t.state.as_ref().unwrap();
    assert_eq!(calculated.value, State::Done);
    assert!(calculated
        .reasons
        .iter()
        .any(|r| r.key == ReasonKey::RecordsMerge));
}

#[test]
fn at_describes_the_fetched_main_when_the_checkout_is_behind() {
    let fx = Fixture::new();
    let start = base(&fx);
    fx.write(
        "project-management/tasks/TSK-12.md",
        &task_record("TSK-12", "todo", None, ""),
    );
    let old = fx.commit(&[start], "docs(records): add TSK-12");
    // the checkout stays at `old`; the fetched main moved on
    fx.main_at(old);
    fx.write(
        "project-management/tasks/TSK-12.md",
        &task_record("TSK-12", "complete", None, ""),
    );
    fx.write(
        "project-management/tasks/TSK-13.md",
        &task_record("TSK-13", "todo", None, ""),
    );
    fx.write("src.txt", "work\n");
    let fetched = fx.commit(&[old], "feat(core): add the thing (TSK-12) (#30)");
    fx.repo
        .reference("refs/remotes/origin/main", fetched, true, "fixture fetch")
        .unwrap();
    // index and working tree back to `old`; `TSK-13.md` was only staged
    let old_commit = fx.repo.find_object(old, None).unwrap();
    fx.repo
        .reset(&old_commit, git2::ResetType::Hard, None)
        .unwrap();

    let board = fx.export_at(&fetched.to_string()).unwrap();
    assert_eq!(board.repository.commit, fetched.to_string());
    assert_eq!(
        board.repository.main.value.as_ref().unwrap().commit,
        fetched.to_string()
    );
    assert!(!board.repository.uncommitted_changes);
    // the records come from the named commit, not from the checkout
    assert_eq!(state(&board, "TSK-12"), State::Done);
    assert_eq!(
        task(&board, "TSK-12").record_status.value.as_deref(),
        Some("complete")
    );
    // readiness reads the working tree at `old`, so an open task without a
    // branch is unknown, with the reason
    let open = task(&board, "TSK-13");
    assert_eq!(state(&board, "TSK-13"), State::Unknown);
    assert_eq!(open.readiness.reasons[0].key, ReasonKey::SourceOld);

    // an older commit of main is described as it was
    let earlier = fx.export_at(&old.to_string()).unwrap();
    assert_eq!(
        earlier.repository.main.value.as_ref().unwrap().commit,
        old.to_string()
    );
    assert_eq!(state(&earlier, "TSK-12"), State::ToDo);
    assert!(earlier.tasks.iter().all(|t| t.id != "TSK-13"));

    // without the option nothing changes: the checkout's records are read
    let plain = fx.export();
    assert_eq!(plain.repository.commit, old.to_string());
    assert!(plain.tasks.iter().all(|t| t.id != "TSK-13"));
}

#[test]
fn at_refuses_a_commit_that_is_not_a_commit_of_main() {
    let fx = Fixture::new();
    let start = base(&fx);
    fx.write("src.txt", "side\n");
    let side = fx.commit(&[start], "feat: a commit only a branch holds");
    fx.branch("task/TSK-14-x", side);
    fx.write("other.txt", "main\n");
    let main_only = fx.commit(&[start], "chore: main moves");
    fx.main_at(main_only);
    let foreign = fx.export_at(&side.to_string()).unwrap_err();
    assert!(foreign.contains("is not a commit of"), "{foreign}");
    // brought into main by a merge, yet not on main's first-parent history
    let merged = fx.commit(
        &[main_only, side],
        "Merge pull request #31 from owner/task/TSK-14-x",
    );
    fx.main_at(merged);
    let second_parent = fx.export_at(&side.to_string()).unwrap_err();
    assert!(
        second_parent.contains("is not a commit of"),
        "{second_parent}"
    );
    // a name that is no commit at all
    assert!(fx
        .export_at("no-such-commit")
        .unwrap_err()
        .contains("no commit by that name"));
}

#[test]
fn a_branch_with_no_commits_of_its_own_is_not_in_progress() {
    let fx = Fixture::new();
    let start = base(&fx);
    fx.write(
        "project-management/tasks/TSK-9.md",
        &task_record("TSK-9", "todo", None, ""),
    );
    let tip = fx.commit(&[start], "docs(records): add TSK-9");
    fx.branch("task/TSK-9-x", tip);
    fx.main_at(tip);
    let board = fx.export();
    assert_eq!(state(&board, "TSK-9"), State::ToDo);
    assert!(task(&board, "TSK-9")
        .ready_to_merge
        .reasons
        .iter()
        .any(|r| r.key == ReasonKey::NoOwnCommits));
}

#[test]
fn a_damaged_record_is_listed_and_hides_no_other_record() {
    let fx = Fixture::new();
    let start = base(&fx);
    fx.write(
        "project-management/tasks/TSK-10.md",
        &task_record("TSK-10", "todo", None, ""),
    );
    fx.write(
        "project-management/tasks/TSK-11.md",
        "---\nid: TSK-11\nstatus: [unclosed\n---\n",
    );
    let tip = fx.commit(&[start], "docs(records): add two records");
    fx.main_at(tip);
    let board = fx.export();
    assert_eq!(board.damaged_records.len(), 1);
    assert!(board.damaged_records[0].path.ends_with("TSK-11.md"));
    assert!(board.tasks.iter().any(|t| t.id == "TSK-10"));
}

/// A record of `size` bytes: a valid task record padded in its body.
fn record_of_size(id: &str, size: usize) -> String {
    let mut text = task_record(id, "todo", None, "");
    assert!(text.len() < size);
    text.push_str(&"x".repeat(size - text.len() - 1));
    text.push('\n');
    assert_eq!(text.len(), size);
    text
}

#[test]
fn a_record_larger_than_4_mib_is_listed_as_damaged_from_the_folder_and_from_main() {
    let limit = 4 * 1024 * 1024;
    assert_eq!(
        codeflow_core::board::FILE_LIMIT,
        u64::try_from(limit).unwrap()
    );
    let fx = Fixture::new();
    let start = base(&fx);
    fx.write(
        "project-management/tasks/TSK-12.md",
        &record_of_size("TSK-12", limit),
    );
    fx.write(
        "project-management/tasks/TSK-13.md",
        &record_of_size("TSK-13", limit + 1),
    );
    let tip = fx.commit(&[start], "docs(records): add two large records");
    fx.main_at(tip);
    let expected = format!("the file is larger than {limit} bytes");
    for board in [fx.export(), fx.export_at(&tip.to_string()).unwrap()] {
        assert_eq!(
            board.damaged_records.len(),
            1,
            "{:?}",
            board.damaged_records
        );
        assert!(board.damaged_records[0].path.ends_with("TSK-13.md"));
        assert!(
            board.damaged_records[0].error.contains(&expected),
            "{}",
            board.damaged_records[0].error
        );
        assert!(board.tasks.iter().any(|t| t.id == "TSK-12"));
        assert!(!board.tasks.iter().any(|t| t.id == "TSK-13"));
    }
}

#[test]
fn a_goal_record_larger_than_4_mib_is_refused_by_goal_check() {
    let limit = 4 * 1024 * 1024;
    let fx = Fixture::new();
    let start = base(&fx);
    fx.main_at(start);
    fx.write("project-management/goal.md", &"x".repeat(limit + 1));
    let error = codeflow_core::board::goal::check(fx.root(), None).unwrap_err();
    assert!(
        error.contains(&format!("the file is larger than {limit} bytes")),
        "{error}"
    );
}

#[test]
fn the_same_repository_read_twice_gives_the_same_bytes() {
    let fx = Fixture::new();
    let start = base(&fx);
    fx.write(
        "project-management/tasks/TSK-12.md",
        &task_record("TSK-12", "complete", None, ""),
    );
    let tip = fx.commit(&[start], "feat: thing (TSK-12) (#1)");
    fx.main_at(tip);
    let first = doc::to_file_bytes(&fx.export()).unwrap();
    let second = doc::to_file_bytes(&fx.export()).unwrap();
    assert_eq!(first, second);
    let board: Board = serde_json::from_slice(&first).unwrap();
    assert_eq!(board.digest, doc::digest(&board).unwrap());
}

struct NoHost;
impl BoardHost for NoHost {
    fn read(&self, _: &Path, _: Option<&str>) -> Result<HostAnswer, String> {
        Err("`gh` did not start: no such file".to_string())
    }
}

#[test]
fn no_host_changes_only_the_host_facts() {
    let fx = Fixture::new();
    let start = base(&fx);
    fx.write(
        "project-management/tasks/TSK-13.md",
        &task_record("TSK-13", "complete", None, ""),
    );
    let tip = fx.commit(&[start], "feat: thing (TSK-13) (#1)");
    fx.main_at(tip);
    let offline = fx.export();
    let mut options = fx.options();
    options.offline = false;
    let online =
        export::collect_with(fx.root(), &options, Some(&NoHost), "2026-12-26T00:00:00Z").unwrap();
    // Every calculated result and every Git fact is the same; only the
    // wording of a missing approval differs (offline names `--offline`).
    for (on, off) in online.tasks.iter().zip(&offline.tasks) {
        assert_eq!(on.state, off.state);
        assert_eq!(on.on_main, off.on_main);
        assert_eq!(on.ready_to_merge, off.ready_to_merge);
        assert_eq!(on.facts.merge_on_main, off.facts.merge_on_main);
    }
    assert_eq!(
        online.main_test.missing.as_ref().unwrap().key,
        ReasonKey::HostFailed
    );
    let host = online.sources.iter().find(|s| s.id == "host").unwrap();
    assert!(!host.read);
}

struct OneMergedPr(Oid);
impl BoardHost for OneMergedPr {
    fn read(&self, _: &Path, _: Option<&str>) -> Result<HostAnswer, String> {
        Ok(HostAnswer {
            host: "github.com".into(),
            repository: "owner/fixture".into(),
            pull_requests: vec![HostPr {
                number: 21,
                head_branch: "task/TSK-14-x".into(),
                head_commit: "a".repeat(40),
                draft: false,
                merged: true,
                merge_commit: Some(self.0.to_string()),
                approved_commit: None,
                approved_at: None,
                head_checks: Some(TestResult::Passed),
                head_checks_at: None,
                created_at: None,
                last_fix_at: Err("not read for a merged pull request".into()),
            }],
            main_checks: Some((TestResult::Passed, "https://example.invalid/c".into())),
        })
    }
}

#[test]
fn a_squash_without_the_task_number_is_proven_only_by_the_host() {
    let fx = Fixture::new();
    let start = base(&fx);
    fx.write(
        "project-management/tasks/TSK-14.md",
        &task_record("TSK-14", "complete", None, ""),
    );
    let squash = fx.commit(&[start], "feat: thing without a number (#21)");
    fx.main_at(squash);
    assert!(task(&fx.export(), "TSK-14").not_proven);
    let mut options = fx.options();
    options.offline = false;
    let online = export::collect_with(
        fx.root(),
        &options,
        Some(&OneMergedPr(squash)),
        "2026-12-26T00:00:00Z",
    )
    .unwrap();
    let merge = task(&online, "TSK-14")
        .facts
        .merge_on_main
        .value
        .clone()
        .unwrap();
    assert_eq!(serde_json::to_value(merge.found_by).unwrap(), "host_pr");
    assert_eq!(state(&online, "TSK-14"), State::Done);
    assert_eq!(
        online.main_test.value.as_ref().unwrap().result,
        TestResult::Passed
    );
}

#[test]
fn the_example_parses_and_its_digest_holds() {
    let bytes = std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/board/board-v1-example.json"),
    )
    .unwrap();
    let board: Board = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(board.digest, doc::digest(&board).unwrap());
    assert_eq!(doc::to_file_bytes(&board).unwrap(), bytes);
}
