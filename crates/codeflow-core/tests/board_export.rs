//! `codeflow board export` on fixture repositories (TSK-1741, ADR-0108).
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

/// The committer time of every fixture commit, epoch seconds.
const FIXTURE_TIME: u64 = 1_766_000_000;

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
            &git2::Time::new(FIXTURE_TIME.cast_signed(), 0),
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

    /// Record a local full test run of `revision`, as `codeflow test` does,
    /// written at the fixture's commit time, which is the export's `as_of`.
    fn full_run(&self, run: &str, revision: Oid, passed: bool) {
        self.full_run_at(run, revision, passed, FIXTURE_TIME);
    }

    /// [`Self::full_run`], with its run.json written at `seconds`.
    fn full_run_at(&self, run: &str, revision: Oid, passed: bool, seconds: u64) {
        self.full_run_with(run, revision, passed, true, seconds);
    }

    /// [`Self::full_run_at`], in a working tree that was `clean` or not.
    fn full_run_with(&self, run: &str, revision: Oid, passed: bool, clean: bool, seconds: u64) {
        let dir: PathBuf = export::gate_runs_dir(self.root(), self.home.path()).join(run);
        std::fs::create_dir_all(&dir).unwrap();
        let value = serde_json::json!({
            "schema_version": 2, "run_id": run, "revision": revision.to_string(),
            "mode": "full", "passed": passed, "complete": true, "clean": clean,
            "outcomes": [],
        });
        let path = dir.join("run.json");
        std::fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds))
            .unwrap();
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
    // The squash carries work beside the record; a records-only squash
    // proves nothing.
    fx.write("src.txt", "work\n");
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
    // local run's time is when its run.json was written on this machine
    let facts = &task(&board, "TSK-8").facts;
    let approval = facts.approved_commit.value.as_ref().unwrap();
    assert_eq!(approval.time.value.as_deref(), Some("2025-12-17T19:33:20Z"));
    let run = facts.last_full_test.value.as_ref().unwrap();
    assert!(run.time.value.is_some(), "{:?}", run.time);
    assert_eq!(run.time.source.as_deref(), Some("run:run-1"));
}

#[test]
fn a_full_test_with_uncommitted_changes_does_not_count_for_the_commit() {
    let fx = Fixture::new();
    let (_, work, _) = reviewed_branch(&fx, "TSK-8", false);
    fx.full_run_with("run-1", work, true, false, FIXTURE_TIME);
    let board = fx.export();
    let t = task(&board, "TSK-8");
    assert_ne!(serde_json::to_value(t.ready_to_merge.value).unwrap(), "yes");
    assert_eq!(
        t.facts.last_full_test.value.as_ref().unwrap().result,
        TestResult::Incomplete
    );
}

/// A review that rejects the head is no approval, alone or beside an
/// approval of the same commit, also when the checkout's record approves.
#[test]
fn a_rejected_review_of_the_head_is_no_approval() {
    for (beside_an_approval, checkout_approves) in [(false, false), (true, false), (false, true)] {
        let fx = Fixture::new();
        let (main_tip, work, _) = reviewed_branch(&fx, "TSK-8", false);
        let approved = acceptance(&work.to_string());
        let rejected = approved.replace("verdict: approved", "verdict: rejected");
        let closeout = if beside_an_approval {
            format!("{approved}\n{rejected}")
        } else {
            rejected
        };
        let path = "project-management/tasks/TSK-8.md";
        fx.write("src.txt", "work\n");
        fx.write(path, &task_record("TSK-8", "complete", None, &closeout));
        let head = fx.commit(&[work], "docs(records): review TSK-8");
        fx.branch("task/TSK-8-x", head);
        fx.main_at(main_tip);
        if checkout_approves {
            fx.write(path, &task_record("TSK-8", "todo", None, &approved));
        }
        fx.full_run("run-1", work, true);
        let board = fx.export();
        let t = task(&board, "TSK-8");
        assert!(t.facts.approved_commit.value.is_none());
        assert_ne!(serde_json::to_value(t.ready_to_merge.value).unwrap(), "yes");
    }
}

#[test]
fn a_full_test_written_after_as_of_does_not_make_it_ready() {
    let fx = Fixture::new();
    let (_, work, _) = reviewed_branch(&fx, "TSK-8", false);
    // The run is an hour later than the commit the board describes.
    fx.full_run_at("run-1", work, true, FIXTURE_TIME + 3600);
    let board = fx.export();
    let t = task(&board, "TSK-8");
    assert_eq!(
        serde_json::to_value(t.ready_to_merge.value).unwrap(),
        "unknown"
    );
    assert!(t
        .ready_to_merge
        .reasons
        .iter()
        .any(|r| r.key == ReasonKey::SourceOld && r.detail.contains("after as_of")));
    assert_ne!(state(&board, "TSK-8"), State::ReadyToMerge);
}

/// The run folder `run` with a run.json of `bytes`, written at `seconds`.
fn raw_run(fx: &Fixture, run: &str, bytes: &[u8], seconds: u64) {
    let dir: PathBuf = export::gate_runs_dir(fx.root(), fx.home.path()).join(run);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("run.json");
    std::fs::write(&path, bytes).unwrap();
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds))
        .unwrap();
}

#[test]
fn a_newer_run_that_cannot_be_read_leaves_no_older_green_run_standing() {
    let fx = Fixture::new();
    let (_, work, _) = reviewed_branch(&fx, "TSK-8", false);
    fx.full_run_at("run-1", work, true, FIXTURE_TIME - 60);
    // A later run whose record is damaged: it may be a red run of the head.
    raw_run(&fx, "run-2", b"{ not json", FIXTURE_TIME - 30);
    let board = fx.export();
    assert_ne!(state(&board, "TSK-8"), State::ReadyToMerge);
    let text = serde_json::to_string(task(&board, "TSK-8")).unwrap();
    assert!(
        text.contains("run-2") && text.contains("cannot be read"),
        "{text}"
    );
}

#[test]
fn a_newer_run_record_without_a_mode_is_a_damaged_run() {
    let fx = Fixture::new();
    let (_, work, _) = reviewed_branch(&fx, "TSK-8", false);
    fx.full_run_at("run-1", work, true, FIXTURE_TIME - 60);
    let record = serde_json::json!({
        "schema_version": 2, "run_id": "run-2", "revision": work.to_string(),
        "passed": false, "complete": true, "outcomes": [],
    });
    raw_run(
        &fx,
        "run-2",
        &serde_json::to_vec(&record).unwrap(),
        FIXTURE_TIME - 30,
    );
    let board = fx.export();
    assert_ne!(state(&board, "TSK-8"), State::ReadyToMerge);
    let text = serde_json::to_string(task(&board, "TSK-8")).unwrap();
    assert!(text.contains("names no mode"), "{text}");
}

#[cfg(unix)]
#[test]
fn a_damaged_run_in_an_old_folder_may_still_be_the_newest() {
    let fx = Fixture::new();
    let (_, work, _) = reviewed_branch(&fx, "TSK-8", false);
    fx.full_run_at("run-1", work, true, FIXTURE_TIME - 30);
    // A record that is a link: its own time cannot be read, and its
    // folder's time is older than the green run.
    let dir: PathBuf = export::gate_runs_dir(fx.root(), fx.home.path()).join("run-0");
    std::fs::create_dir_all(&dir).unwrap();
    let target = fx.home.path().join("elsewhere.json");
    std::fs::write(&target, b"{}").unwrap();
    std::os::unix::fs::symlink(&target, dir.join("run.json")).unwrap();
    std::fs::File::open(&dir)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(FIXTURE_TIME - 3600))
        .unwrap();
    let board = fx.export();
    assert_ne!(state(&board, "TSK-8"), State::ReadyToMerge);
    let text = serde_json::to_string(task(&board, "TSK-8")).unwrap();
    assert!(
        text.contains("run-0") && text.contains("cannot be read"),
        "{text}"
    );
}

#[test]
fn an_oversized_run_keeps_its_own_time() {
    let limit = usize::try_from(codeflow_core::board::FILE_LIMIT).unwrap();
    let too_large = vec![b' '; limit + 1];
    // Older than the green run: the green run stands.
    let fx = Fixture::new();
    let (_, work, _) = reviewed_branch(&fx, "TSK-8", false);
    raw_run(&fx, "run-1", &too_large, FIXTURE_TIME - 3600);
    fx.full_run_at("run-2", work, true, FIXTURE_TIME - 30);
    assert_eq!(state(&fx.export(), "TSK-8"), State::ReadyToMerge);
    // Newer than the green run: the test is unknown.
    let fx = Fixture::new();
    let (_, work, _) = reviewed_branch(&fx, "TSK-8", false);
    fx.full_run_at("run-1", work, true, FIXTURE_TIME - 3600);
    raw_run(&fx, "run-2", &too_large, FIXTURE_TIME - 30);
    let board = fx.export();
    assert_ne!(state(&board, "TSK-8"), State::ReadyToMerge);
    let text = serde_json::to_string(task(&board, "TSK-8")).unwrap();
    assert!(
        text.contains("run-2") && text.contains("cannot be read"),
        "{text}"
    );
}

#[test]
fn an_older_run_that_cannot_be_read_leaves_the_newer_green_run_standing() {
    let fx = Fixture::new();
    let (_, work, _) = reviewed_branch(&fx, "TSK-8", false);
    raw_run(&fx, "run-1", b"{ not json", FIXTURE_TIME - 60);
    fx.full_run_at("run-2", work, true, FIXTURE_TIME - 30);
    let board = fx.export();
    assert_eq!(state(&board, "TSK-8"), State::ReadyToMerge);
}

#[cfg(unix)]
#[test]
fn a_run_record_that_is_a_link_is_never_read() {
    let fx = Fixture::new();
    let (_, work, _) = reviewed_branch(&fx, "TSK-8", false);
    // A green record outside the run folder, reached through a link.
    let outside = fx.home.path().join("elsewhere.json");
    std::fs::write(
        &outside,
        serde_json::to_vec(&serde_json::json!({
            "schema_version": 2, "run_id": "run-1", "revision": work.to_string(),
            "mode": "full", "passed": true, "complete": true, "outcomes": [],
        }))
        .unwrap(),
    )
    .unwrap();
    let dir: PathBuf = export::gate_runs_dir(fx.root(), fx.home.path()).join("run-1");
    std::fs::create_dir_all(&dir).unwrap();
    std::os::unix::fs::symlink(&outside, dir.join("run.json")).unwrap();
    let board = fx.export();
    assert_ne!(state(&board, "TSK-8"), State::ReadyToMerge);
    let text = serde_json::to_string(task(&board, "TSK-8")).unwrap();
    assert!(text.contains("cannot be read"), "{text}");
}

#[test]
fn a_newer_failed_run_in_an_earlier_named_folder_hides_no_older_green_run() {
    let fx = Fixture::new();
    let (_, work, _) = reviewed_branch(&fx, "TSK-8", false);
    // Random UUID folders do not sort in write-time order: the older green
    // run's folder name sorts after the newer failed run's folder name.
    fx.full_run_at("ffff-older-green", work, true, FIXTURE_TIME - 60);
    fx.full_run_at("0000-newer-red", work, false, FIXTURE_TIME - 30);
    let board = fx.export();
    let t = task(&board, "TSK-8");
    assert_eq!(t.ready_to_merge.value, doc::YesNo::No);
    assert_ne!(state(&board, "TSK-8"), State::ReadyToMerge);
    let test = t.facts.last_full_test.value.as_ref().unwrap();
    assert_eq!(test.run, "0000-newer-red");
    assert_eq!(test.result, TestResult::Failed);
}

#[test]
fn a_newer_failed_main_run_in_an_earlier_named_folder_breaks_test_proof() {
    let fx = Fixture::new();
    let start = base(&fx);
    fx.write(
        "project-management/goal.md",
        "---\nstatement: \"Keep tests green.\"\nfinished_when:\n  - id: unit-green\n    text: \"Unit tests pass.\"\n    proven_by: [\"test:unit\"]\ndeliveries:\n  - id: unit\n    outcome: \"Green unit target.\"\n    priority: high\n    scope: []\n    proven_by: [\"test:unit\"]\n---\n",
    );
    let main_tip = fx.commit(&[start], "docs(goal): add test proof");
    fx.main_at(main_tip);

    let write_main_run = |folder: &str, passed: bool, seconds: u64| {
        let state = if passed { "passed" } else { "failed" };
        let value = serde_json::json!({
            "schema_version": 2,
            "run_id": folder,
            "revision": main_tip.to_string(),
            "mode": "full",
            "passed": passed,
            "complete": true,
            "clean": true,
            "outcomes": [{"name": "unit", "state": state}],
        });
        raw_run(&fx, folder, &serde_json::to_vec(&value).unwrap(), seconds);
    };
    write_main_run("ffff-older-green", true, FIXTURE_TIME - 60);
    write_main_run("0000-newer-red", false, FIXTURE_TIME - 30);

    let board = fx.export();
    let goal = board.goal.value.as_ref().expect("goal present");
    assert_eq!(
        goal.deliveries[0].state.value,
        State::InProgress,
        "newer red run on main must beat older green run in a later-sorting folder: {:?}",
        goal.deliveries[0].state
    );
}

#[test]
fn two_runs_with_the_same_write_time_leave_the_test_unknown() {
    let fx = Fixture::new();
    let (_, work, _) = reviewed_branch(&fx, "TSK-8", false);
    fx.full_run_at("0000-run-red", work, false, FIXTURE_TIME - 30);
    fx.full_run_at("ffff-run-green", work, true, FIXTURE_TIME - 30);
    let board = fx.export();
    let t = task(&board, "TSK-8");
    assert_eq!(t.ready_to_merge.value, doc::YesNo::Unknown);
    assert_eq!(state(&board, "TSK-8"), State::Unknown);
    let missing = t
        .facts
        .last_full_test
        .missing
        .as_ref()
        .expect("tied runs leave last_full_test missing");
    assert_eq!(missing.key, ReasonKey::NoFullTest);
    assert!(
        missing.detail.contains("same write time"),
        "{}",
        missing.detail
    );
}

#[test]
fn a_newer_green_run_in_an_earlier_named_folder_beats_an_older_red_run() {
    let fx = Fixture::new();
    let (_, work, _) = reviewed_branch(&fx, "TSK-8", false);
    fx.full_run_at("ffff-older-red", work, false, FIXTURE_TIME - 60);
    fx.full_run_at("0000-newer-green", work, true, FIXTURE_TIME - 30);
    let board = fx.export();
    let t = task(&board, "TSK-8");
    assert_eq!(t.ready_to_merge.value, doc::YesNo::Yes);
    assert_eq!(state(&board, "TSK-8"), State::ReadyToMerge);
    let test = t.facts.last_full_test.value.as_ref().unwrap();
    assert_eq!(test.run, "0000-newer-green");
    assert_eq!(test.result, TestResult::Passed);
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
fn a_reviewed_commit_that_reached_main_in_a_records_merge_is_not_proven() {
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
    assert!(t.facts.merge_on_main.value.is_none());
    let why = t.facts.merge_on_main.missing.as_ref().unwrap();
    assert_eq!(why.key, ReasonKey::RecordsMerge);
    assert!(
        why.detail.contains(&records_landed.to_string()),
        "{}",
        why.detail
    );
    assert!(t.not_proven);
    let calculated = t.state.as_ref().unwrap();
    assert_eq!(calculated.value, State::ToDo);
    assert!(calculated
        .reasons
        .iter()
        .any(|r| r.key == ReasonKey::RecordsMerge));
}

#[test]
fn a_partial_clone_gives_no_readiness_and_says_why() {
    let fx = Fixture::new();
    let start = base(&fx);
    fx.write(
        "project-management/tasks/TSK-31.md",
        &task_record("TSK-31", "todo", None, ""),
    );
    let tip = fx.commit(&[start], "docs(records): add TSK-31");
    fx.main_at(tip);
    fx.repo
        .config()
        .unwrap()
        .set_str("remote.origin.promisor", "true")
        .unwrap();
    let board = fx.export();
    let readiness = &task(&board, "TSK-31").readiness;
    assert!(readiness.value.is_none(), "{readiness:?}");
    assert!(
        readiness
            .reasons
            .iter()
            .any(|r| r.detail.contains("partial clone")),
        "{readiness:?}"
    );
    assert_eq!(state(&board, "TSK-31"), State::Unknown);
}

/// A squash of TSK-21 on main, then its revert.
fn squash_then_revert(fx: &Fixture) -> (Oid, Oid) {
    let start = base(fx);
    fx.write(
        "project-management/tasks/TSK-21.md",
        &task_record("TSK-21", "complete", None, ""),
    );
    fx.write("src.txt", "work\n");
    let squash = fx.commit(&[start], "feat(core): add the thing (TSK-21) (#40)");
    fx.write("src.txt", "");
    let revert = fx.commit(
        &[squash],
        &format!(
            "Revert \"feat(core): add the thing (TSK-21) (#40)\"\n\nThis reverts commit {squash}.\n"
        ),
    );
    (squash, revert)
}

#[test]
fn a_reverted_merge_proves_nothing() {
    let fx = Fixture::new();
    let (squash, revert) = squash_then_revert(&fx);
    fx.main_at(revert);
    let board = fx.export();
    let t = task(&board, "TSK-21");
    assert!(t.facts.merge_on_main.value.is_none());
    let why = t.facts.merge_on_main.missing.as_ref().unwrap();
    assert_eq!(why.key, ReasonKey::NoMerge);
    assert!(why.detail.contains(&squash.to_string()), "{}", why.detail);
    assert!(why.detail.contains(&revert.to_string()), "{}", why.detail);
    assert!(t.not_proven);
    assert_eq!(state(&board, "TSK-21"), State::ToDo);
}

#[test]
fn a_landing_that_brings_a_commit_and_its_revert_proves_nothing() {
    // One merge brings both the work and its revert; the walk inside the
    // merge must see them in the order of ancestry.
    let fx = Fixture::new();
    let start = base(&fx);
    fx.write(
        "project-management/tasks/TSK-210.md",
        &task_record("TSK-210", "complete", None, ""),
    );
    let main_tip = fx.commit(&[start], "docs(records): add TSK-210");
    fx.write("src.txt", "work\n");
    let work = fx.commit(&[main_tip], "feat(core): add the thing (TSK-210) (#50)");
    fx.write("src.txt", "");
    let revert = fx.commit(
        &[work],
        &format!(
            "Revert \"feat(core): add the thing (TSK-210) (#50)\"\n\nThis reverts commit {work}.\n"
        ),
    );
    // The merge commit is built from the reverted tree.
    let merge = fx.commit(
        &[main_tip, revert],
        "Merge pull request #51 from owner/chore/sweep",
    );
    fx.main_at(merge);
    let board = fx.export();
    let t = task(&board, "TSK-210");
    assert!(
        t.facts.merge_on_main.value.is_none(),
        "{:?}",
        t.facts.merge_on_main
    );
    assert_eq!(
        t.facts.merge_on_main.missing.as_ref().map(|r| r.key),
        Some(ReasonKey::NoMerge)
    );
    assert!(t.not_proven);
    assert_eq!(state(&board, "TSK-210"), State::ToDo);
}

#[test]
fn a_merge_after_the_revert_is_the_new_landing() {
    let fx = Fixture::new();
    let (_, revert) = squash_then_revert(&fx);
    fx.write("src.txt", "work, again\n");
    let again = fx.commit(&[revert], "feat(core): add the thing again (TSK-21) (#41)");
    fx.main_at(again);
    let board = fx.export();
    let merge = task(&board, "TSK-21")
        .facts
        .merge_on_main
        .value
        .clone()
        .unwrap();
    assert_eq!(merge.commit, again.to_string());
    assert_eq!(merge.pr, Some(41));
    assert_eq!(state(&board, "TSK-21"), State::Done);
}

#[test]
fn a_revert_of_the_revert_brings_the_proof_back() {
    let fx = Fixture::new();
    let (_, revert) = squash_then_revert(&fx);
    fx.write("src.txt", "work\n");
    let back = fx.commit(
        &[revert],
        &format!("Revert \"Revert the thing\"\n\nThis reverts commit {revert}.\n"),
    );
    fx.main_at(back);
    let board = fx.export();
    let merge = task(&board, "TSK-21")
        .facts
        .merge_on_main
        .value
        .clone()
        .unwrap();
    assert_eq!(merge.commit, back.to_string());
    assert_eq!(state(&board, "TSK-21"), State::Done);
}

#[test]
fn a_reviewed_commit_counts_only_from_the_record_on_main() {
    let fx = Fixture::new();
    let start = base(&fx);
    let path = "project-management/tasks/TSK-22.md";
    fx.write(path, &task_record("TSK-22", "todo", None, ""));
    let records = fx.commit(&[start], "docs(records): add TSK-22");
    // work that names no task reaches main
    fx.write("src.txt", "work\n");
    let work = fx.commit(&[records], "feat: work");
    let landed = fx.commit(
        &[records, work],
        "Merge pull request #50 from owner/feature-y",
    );
    // the branch moves on and its record claims `work` as reviewed; main's
    // record names no reviewed commit
    fx.write(
        path,
        &task_record("TSK-22", "complete", None, &acceptance(&work.to_string())),
    );
    let claim = fx.commit(&[landed], "docs(records): claim TSK-22");
    fx.branch("task/TSK-22-claim", claim);
    fx.main_at(landed);
    fx.write(path, &task_record("TSK-22", "complete", None, ""));
    let board = fx.export();
    let t = task(&board, "TSK-22");
    assert!(
        t.facts.merge_on_main.value.is_none(),
        "{:?}",
        t.facts.merge_on_main
    );
    assert_ne!(state(&board, "TSK-22"), State::Done);
}

#[test]
fn at_describes_the_fetched_main_when_the_checkout_is_behind() {
    let fx = Fixture::new();
    let start = base(&fx);
    // Ids of three digits, as the work graph that readiness reads needs.
    fx.write(
        "project-management/tasks/TSK-112.md",
        &task_record("TSK-112", "todo", None, ""),
    );
    let old = fx.commit(&[start], "docs(records): add TSK-112");
    // the checkout stays at `old`; the fetched main moved on
    fx.main_at(old);
    fx.write(
        "project-management/tasks/TSK-112.md",
        &task_record("TSK-112", "complete", None, ""),
    );
    fx.write(
        "project-management/tasks/TSK-113.md",
        &task_record("TSK-113", "todo", None, ""),
    );
    fx.write("src.txt", "work\n");
    let fetched = fx.commit(&[old], "feat(core): add the thing (TSK-112) (#30)");
    fx.repo
        .reference("refs/remotes/origin/main", fetched, true, "fixture fetch")
        .unwrap();
    // index and working tree back to `old`; `TSK-113.md` was only staged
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
    assert_eq!(state(&board, "TSK-112"), State::Done);
    assert_eq!(
        task(&board, "TSK-112").record_status.value.as_deref(),
        Some("complete")
    );
    // readiness reads the working tree at `old`, so an open task without a
    // branch is unknown, with the reason
    let open = task(&board, "TSK-113");
    assert_eq!(state(&board, "TSK-113"), State::Unknown);
    assert_eq!(open.readiness.reasons[0].key, ReasonKey::SourceOld);

    // an older commit of main is described as it was
    let earlier = fx.export_at(&old.to_string()).unwrap();
    assert_eq!(
        earlier.repository.main.value.as_ref().unwrap().commit,
        old.to_string()
    );
    assert_eq!(
        state(&earlier, "TSK-112"),
        State::ToDo,
        "{:?}",
        task(&earlier, "TSK-112").state
    );
    assert!(earlier.tasks.iter().all(|t| t.id != "TSK-113"));

    // without the option nothing changes: the checkout's records are read
    let plain = fx.export();
    assert_eq!(plain.repository.commit, old.to_string());
    assert!(plain.tasks.iter().all(|t| t.id != "TSK-113"));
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
    // An id of three digits, as the work graph that readiness reads needs.
    fx.write(
        "project-management/tasks/TSK-900.md",
        &task_record("TSK-900", "todo", None, ""),
    );
    let tip = fx.commit(&[start], "docs(records): add TSK-900");
    fx.branch("task/TSK-900-x", tip);
    fx.main_at(tip);
    let board = fx.export();
    assert_eq!(
        state(&board, "TSK-900"),
        State::ToDo,
        "{:?}",
        task(&board, "TSK-900").state
    );
    assert!(task(&board, "TSK-900")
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
    assert_eq!(
        board.damaged_records[0].path,
        "project-management/tasks/TSK-11.md"
    );
    // The error names the file by its path in the repository only.
    let error = &board.damaged_records[0].error;
    let root = fx.root().display().to_string();
    assert!(!error.contains(&root), "{error}");
    assert!(
        error.contains("project-management/tasks/TSK-11.md"),
        "{error}"
    );
    assert!(board.tasks.iter().any(|t| t.id == "TSK-10"));
}

#[test]
fn the_error_of_a_damaged_record_never_quotes_a_value_of_it() {
    let fx = Fixture::new();
    let start = base(&fx);
    // A status no record may have: the parser's message names the value.
    fx.write(
        "project-management/tasks/TSK-11.md",
        "---\nid: TSK-11\ntitle: t\nstatus: private-value-4711\n---\n",
    );
    let tip = fx.commit(&[start], "docs(records): add a damaged record");
    fx.main_at(tip);
    for board in [fx.export(), fx.export_at(&tip.to_string()).unwrap()] {
        assert_eq!(
            board.damaged_records.len(),
            1,
            "{:?}",
            board.damaged_records
        );
        let error = &board.damaged_records[0].error;
        assert!(!error.contains("private-value-4711"), "{error}");
        assert!(
            error.contains("project-management/tasks/TSK-11.md"),
            "{error}"
        );
    }
}

#[test]
fn a_task_shows_its_branch_subject_and_closeout_or_why_not() {
    let fx = Fixture::new();
    let start = base(&fx);
    fx.write(
        "project-management/tasks/TSK-30.md",
        &task_record(
            "TSK-30",
            "in_progress",
            None,
            "<!-- a hint -->\n\n- notes: first pass\n",
        ),
    );
    fx.write(
        "project-management/tasks/TSK-31.md",
        &task_record("TSK-31", "todo", None, "<!-- a hint -->\n"),
    );
    let tip = fx.commit(&[start], "docs(records): add two records");
    fx.main_at(tip);
    let work = fx.commit(&[tip], "feat(core): the work of TSK-30\n\nThe body.");
    fx.branch("task/TSK-30-work", work);
    let board = fx.export();

    let with = &task(&board, "TSK-30").facts;
    assert_eq!(
        with.subject.value.as_deref(),
        Some("feat(core): the work of TSK-30")
    );
    assert_eq!(with.closeout.value.as_deref(), Some("- notes: first pass"));

    let without = &task(&board, "TSK-31").facts;
    assert!(without.subject.value.is_none());
    assert_eq!(
        without.subject.missing.as_ref().map(|r| r.key),
        Some(ReasonKey::NoBranch)
    );
    assert!(without.closeout.value.is_none());
    assert_eq!(
        without.closeout.missing.as_ref().map(|r| r.key),
        Some(ReasonKey::NoCloseout)
    );
    assert!(with.left_out.is_empty() && without.left_out.is_empty());
}

#[test]
fn a_path_in_a_persons_folder_or_a_secret_is_left_out_of_subject_and_closeout() {
    use codeflow_core::board::{shareable_text, LEFT_OUT};
    // Built here, so no secret-shaped text is written in this file.
    let token = format!("ghp_{}", "A1b2".repeat(9));
    let fx = Fixture::new();
    let start = base(&fx);
    fx.write(
        "project-management/tasks/TSK-30.md",
        &task_record(
            "TSK-30",
            "in_progress",
            None,
            &format!("- ran it with {token} from ~/work\n- password = \"Zq8vLm3pXr7tWn2k\"\n- see src/home/page.rs\n"),
        ),
    );
    let tip = fx.commit(&[start], "docs(records): add a record");
    fx.main_at(tip);
    let work = fx.commit(&[tip], "fix: read /Users/someone/notes.txt (TSK-30)");
    fx.branch("task/TSK-30-work", work);
    let board = fx.export();
    let facts = &task(&board, "TSK-30").facts;
    assert_eq!(
        facts.subject.value.as_deref(),
        Some("fix: read [left out] (TSK-30)")
    );
    let closeout = facts.closeout.value.as_deref().unwrap();
    assert!(
        !closeout.contains(&token) && !closeout.contains("~/work"),
        "{closeout}"
    );
    assert!(!closeout.contains("Zq8vLm3pXr7tWn2k"), "{closeout}");
    assert!(closeout.contains("src/home/page.rs"), "{closeout}");
    assert_eq!(facts.left_out, ["subject", "closeout"]);

    // The word rules alone.
    for (text, shown) in [
        ("C:\\Users\\someone\\x", LEFT_OUT),
        ("/home/someone/x", LEFT_OUT),
        ("file:///Users/someone/x", LEFT_OUT),
        ("$HOME/x", LEFT_OUT),
        (
            "https://example.com/users/someone",
            "https://example.com/users/someone",
        ),
        ("docs/users/guide.md", "docs/users/guide.md"),
    ] {
        assert_eq!(shareable_text(text).0, shown, "{text}");
    }
    assert_eq!(
        shareable_text("plain text"),
        ("plain text".to_string(), false)
    );

    // A private-key header leaves the whole text out, body and all.
    let header = format!("-----BEGIN {} KEY-----", "OPENSSH PRIVATE");
    let body = "b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQ";
    for text in [
        format!("notes\n{header}\n{body}\n-----END-----\nmore"),
        // Forms the secret check finds only after its normalisation: a
        // zero-width space inside the header, and the header
        // percent-encoded.
        format!(
            "see {}\n{body}",
            header.replace("PRIVATE", "PRI\u{200B}VATE")
        ),
        format!("see {}\n{body}", header.replace(' ', "%20")),
    ] {
        assert_eq!(
            shareable_text(&text),
            (LEFT_OUT.to_string(), true),
            "{text:?}"
        );
    }
    // A header reformatted when copied: lower case, and extra spaces.
    for reformatted in [
        format!("-----begin {} key-----", "rsa private"),
        format!("-----  BEGIN   OPENSSH   {}   KEY  -----", "PRIVATE"),
        format!("---Begin {} Key---", "Private"),
    ] {
        let text = format!("pasted:\n{reformatted}\n{body}");
        assert_eq!(
            shareable_text(&text),
            (LEFT_OUT.to_string(), true),
            "{text:?}"
        );
    }
    // Prose that only mentions a private key, without the dashes, stays
    // readable.
    for prose in [
        "BEGIN by rotating the PRIVATE KEY of the deploy account",
        "begin with the private key - then the rest",
    ] {
        assert_eq!(shareable_text(prose), (prose.to_string(), false));
    }
}

#[test]
fn a_subject_or_closeout_with_a_private_key_header_is_left_out_whole() {
    let header = format!("-----BEGIN {} KEY-----", "RSA PRIVATE");
    let body = "MIIEowIBAAKCAQEAu1SU1LfVLPHCozMxH2Mo4lgOEePzNm0tRgeLezV6ffAt0gunVTLw";
    let fx = Fixture::new();
    let start = base(&fx);
    fx.write(
        "project-management/tasks/TSK-30.md",
        &task_record(
            "TSK-30",
            "in_progress",
            None,
            &format!("- the key was\n{header}\n{body}\n"),
        ),
    );
    let tip = fx.commit(&[start], "docs(records): add a record");
    fx.main_at(tip);
    let work = fx.commit(&[tip], &format!("fix: {header} (TSK-30)"));
    fx.branch("task/TSK-30-work", work);
    let board = fx.export();
    let facts = &task(&board, "TSK-30").facts;
    assert_eq!(facts.subject.value.as_deref(), Some("[left out]"));
    assert_eq!(facts.closeout.value.as_deref(), Some("[left out]"));
    assert_eq!(facts.left_out, ["subject", "closeout"]);
}

#[cfg(unix)]
#[test]
fn at_a_commit_a_task_folder_that_is_a_link_is_named_and_the_epic_is_not_done() {
    let fx = Fixture::new();
    let start = base(&fx);
    fx.write(
        "project-management/epics/EPC-220.md",
        "---\nid: EPC-220\nuid: 00000000-0000-4000-8000-000000000220\ntitle: \"Fixture epic\"\nstatus: in_progress\nwork_type: feat\ncapabilities: []\nadrs: []\nspecs: []\nexternal_refs: []\nparent_line: null\ncreated: 2026-12-20\n---\n\n# EPC-220: Fixture epic\n",
    );
    fx.write(
        "project-management/tasks/TSK-220.md",
        &task_record("TSK-220", "complete", Some("EPC-220"), ""),
    );
    fx.write("src.txt", "work\n");
    let done = fx.commit(&[start], "feat(core): the work (TSK-220) (#60)");
    // A legacy task folder of the epic that is a link: its records cannot
    // be read, so they may hold an open task of the epic.
    std::fs::create_dir_all(fx.root().join("project-management/epics/EPC-220")).unwrap();
    std::os::unix::fs::symlink(
        "/nowhere",
        fx.root().join("project-management/epics/EPC-220/tasks"),
    )
    .unwrap();
    let tip = fx.commit(&[done], "chore: link a folder");
    fx.main_at(tip);
    let board = fx.export_at(&tip.to_string()).unwrap();
    assert!(
        board
            .damaged_records
            .iter()
            .any(|d| d.path == "project-management/epics/EPC-220/tasks"),
        "{:?}",
        board.damaged_records
    );
    assert_eq!(state(&board, "TSK-220"), State::Done);
    let epic = board.epics.iter().find(|e| e.id == "EPC-220").unwrap();
    assert_ne!(epic.state.value, State::Done, "{:?}", epic.state);
}

#[cfg(unix)]
#[test]
fn a_task_record_that_is_a_link_is_named_as_damaged_and_never_read() {
    let fx = Fixture::new();
    let start = base(&fx);
    fx.write(
        "project-management/tasks/TSK-20.md",
        &task_record("TSK-20", "todo", None, ""),
    );
    let tip = fx.commit(&[start], "docs(records): add a record");
    fx.main_at(tip);
    // A record outside the checkout, reached through a link.
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("TSK-21.md");
    std::fs::write(&target, task_record("TSK-21", "todo", None, "")).unwrap();
    std::os::unix::fs::symlink(
        &target,
        fx.root().join("project-management/tasks/TSK-21.md"),
    )
    .unwrap();
    let board = fx.export();
    assert_eq!(
        board.damaged_records.len(),
        1,
        "{:?}",
        board.damaged_records
    );
    assert_eq!(
        board.damaged_records[0].path,
        "project-management/tasks/TSK-21.md"
    );
    assert!(board.damaged_records[0].error.contains("symbolic link"));
    assert!(!board.tasks.iter().any(|t| t.id == "TSK-21"));
    assert!(board.tasks.iter().any(|t| t.id == "TSK-20"));
}

#[cfg(unix)]
#[test]
fn a_records_folder_that_is_a_link_is_named_and_reads_no_record() {
    let fx = Fixture::new();
    let start = base(&fx);
    let tip = fx.commit(&[start], "chore: no records");
    fx.main_at(tip);
    let outside = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(outside.path().join("tasks")).unwrap();
    std::fs::write(
        outside.path().join("tasks/TSK-22.md"),
        task_record("TSK-22", "todo", None, ""),
    )
    .unwrap();
    std::os::unix::fs::symlink(outside.path(), fx.root().join("project-management")).unwrap();
    let board = fx.export();
    assert_eq!(
        board.damaged_records.len(),
        1,
        "{:?}",
        board.damaged_records
    );
    assert_eq!(board.damaged_records[0].path, "project-management");
    assert!(!board.tasks.iter().any(|t| t.id == "TSK-22"));
}

#[cfg(unix)]
#[test]
fn a_folder_of_test_runs_that_cannot_be_read_leaves_the_test_unknown() {
    use std::os::unix::fs::PermissionsExt;
    let fx = Fixture::new();
    let start = base(&fx);
    fx.write(
        "project-management/tasks/TSK-23.md",
        &task_record("TSK-23", "in_progress", None, ""),
    );
    let tip = fx.commit(&[start], "docs(records): add a record");
    fx.main_at(tip);
    let work = fx.commit(&[tip], "feat(core): the work of TSK-23");
    fx.branch("task/TSK-23-work", work);
    fx.full_run("run-1", work, true);
    let runs = export::gate_runs_dir(fx.root(), fx.home.path());
    std::fs::set_permissions(&runs, std::fs::Permissions::from_mode(0o000)).unwrap();
    let board = fx.export();
    std::fs::set_permissions(&runs, std::fs::Permissions::from_mode(0o755)).unwrap();
    let test = &task(&board, "TSK-23").facts.last_full_test;
    assert!(test.value.is_none(), "{test:?}");
    let why = test.missing.as_ref().expect("a reason");
    assert!(why.detail.contains("cannot be read"), "{why:?}");
    assert_eq!(test.source.as_deref(), Some("gate-runs"));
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
                head_checks_unknown: None,
                created_at: None,
                last_fix_at: Err("not read for a merged pull request".into()),
            }],
            main_checks: Some((TestResult::Passed, "https://example.invalid/c".into())),
            main_checks_unknown: None,
            full_test_check: Some("full".into()),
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
    fx.write("src.txt", "work\n");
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
fn a_host_merge_that_changes_only_records_proves_no_work_online_either() {
    let fx = Fixture::new();
    let start = base(&fx);
    fx.write(
        "project-management/tasks/TSK-14.md",
        &task_record("TSK-14", "complete", None, ""),
    );
    // The merged pull request changes only the record.
    let squash = fx.commit(&[start], "docs(records): close it (#21)");
    fx.main_at(squash);
    let mut options = fx.options();
    options.offline = false;
    let online = export::collect_with(
        fx.root(),
        &options,
        Some(&OneMergedPr(squash)),
        "2026-12-26T00:00:00Z",
    )
    .unwrap();
    let t = task(&online, "TSK-14");
    assert!(
        t.facts.merge_on_main.value.is_none(),
        "{:?}",
        t.facts.merge_on_main
    );
    assert_eq!(
        t.facts.merge_on_main.missing.as_ref().map(|r| r.key),
        Some(ReasonKey::RecordsMerge)
    );
    assert!(t.not_proven);
    assert_ne!(state(&online, "TSK-14"), State::Done);
}

/// Merged pull requests of TSK-14: each a number and its merge commit.
struct MergedPrs(Vec<(u64, String)>);
impl BoardHost for MergedPrs {
    fn read(&self, root: &Path, main: Option<&str>) -> Result<HostAnswer, String> {
        let mut answer = OneMergedPr(Oid::from_bytes(&[0; 20]).unwrap()).read(root, main)?;
        let template = answer.pull_requests.remove(0);
        answer.pull_requests = self
            .0
            .iter()
            .map(|(number, commit)| HostPr {
                number: *number,
                merge_commit: Some(commit.clone()),
                ..template.clone()
            })
            .collect();
        Ok(answer)
    }
}

#[test]
fn a_records_only_merge_does_not_hide_a_later_merge_not_yet_fetched() {
    let fx = Fixture::new();
    let start = base(&fx);
    fx.write(
        "project-management/tasks/TSK-14.md",
        &task_record("TSK-14", "complete", None, ""),
    );
    let squash = fx.commit(&[start], "docs(records): close it (#21)");
    fx.main_at(squash);
    let mut options = fx.options();
    options.offline = false;
    // #22 merged later, at a commit this clone has not fetched.
    let host = MergedPrs(vec![(21, squash.to_string()), (22, "b".repeat(40))]);
    let online =
        export::collect_with(fx.root(), &options, Some(&host), "2026-12-26T00:00:00Z").unwrap();
    let t = task(&online, "TSK-14");
    let missing = t.facts.merge_on_main.missing.as_ref().unwrap();
    // Every unknown lookup carries this key today.
    assert_eq!(missing.key, ReasonKey::ShallowHistory, "{missing:?}");
    assert!(!t.not_proven);
    assert!(missing.detail.contains("#22"), "{missing:?}");
    assert_ne!(state(&online, "TSK-14"), State::Done);
}

#[test]
fn a_git_failure_is_named_without_its_message() {
    use codeflow_core::board::git_reason;
    let failure =
        git2::Error::from_str("failed to read object '/Users/someone/repo/.git/objects/ab/cd'");
    let shown = git_reason(&failure);
    assert!(!shown.contains("/Users/"), "{shown}");
    assert!(shown.contains("Git cannot read it"), "{shown}");
    let shallow = git2::Error::from_str("cannot verify history: this clone is shallow at abc");
    assert_eq!(
        git_reason(&shallow),
        "this clone is shallow; fetch its full history"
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
