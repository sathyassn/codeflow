//! A task's record follows its work (TSK-1859). Each case builds a small
//! repository and expects the listing to find the wrong state, and the
//! writer or the landing to write the right one; nothing ever refuses.

use std::cell::Cell;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use git2::{Oid, Repository};

use super::history;
use super::record_match::{
    changes, landing_notes, line_ids, list, list_at, merge_in_progress, merged_branch, open_line,
    pull_request, subject_ids, write, Change, Listing, OpenLine,
};
use sha2::Digest as _;

struct Repo {
    dir: tempfile::TempDir,
    time: Cell<i64>,
}

impl Repo {
    fn new() -> Self {
        let repo = Self {
            dir: tempfile::tempdir().unwrap(),
            time: Cell::new(1_790_000_000),
        };
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.email", "test@example.com"],
            &["config", "user.name", "Test"],
            &["config", "commit.gpgsign", "false"],
            &["config", "core.autocrlf", "false"],
            &["config", "gc.auto", "0"],
        ] {
            repo.git(args);
        }
        repo.write("README.md", "start\n");
        repo.commit_all("chore: start");
        repo
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    fn git(&self, args: &[&str]) -> String {
        self.time.set(self.time.get() + 60);
        let time = self.time.get();
        let out = history::command()
            .arg("-C")
            .arg(self.root())
            .args(args)
            .env("GIT_AUTHOR_DATE", format!("@{time} +0000"))
            .env("GIT_COMMITTER_DATE", format!("@{time} +0000"))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.root().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn remove(&self, path: &str) {
        fs::remove_file(self.root().join(path)).unwrap();
    }

    fn commit_all(&self, message: &str) -> Oid {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "--allow-empty", "-m", message]);
        self.head()
    }

    fn head(&self) -> Oid {
        Oid::from_str(&self.git(&["rev-parse", "HEAD"])).unwrap()
    }

    fn rev(&self, name: &str) -> Oid {
        Oid::from_str(&self.git(&["rev-parse", name])).unwrap()
    }

    /// A task record at `path`, with two criteria and `closeout` as its
    /// Closeout body.
    fn task_at(&self, path: &str, id: &str, status: &str, epic: Option<&str>, closeout: &str) {
        let epic_lines = match epic {
            Some(epic) => format!("epic_id: {epic}\nstandalone_reason: null\n"),
            None => "epic_id: null\nstandalone_reason: \"a test task\"\n".to_string(),
        };
        self.write(
            path,
            &format!(
                "---\nid: {id}\n{epic_lines}title: \"work {id}\"\nstatus: {status}\nwork_type: feat\nspecs: []\ndepends_on: []\nintegration_target: main\ncreated: 2025-01-01\n---\n\n# {id}: work\n\n## Acceptance Criteria\n\n- AC-1 (must) one\n- AC-2 (must) two\n\n## Closeout\n\n{closeout}\n"
            ),
        );
    }

    fn task(&self, id: &str, status: &str, closeout: &str) {
        self.task_at(
            &format!("project-management/tasks/{id}.md"),
            id,
            status,
            None,
            closeout,
        );
    }

    fn epic(&self, id: &str, status: &str) {
        self.write(
            &format!("project-management/epics/{id}.md"),
            &format!(
                "---\nid: {id}\ntitle: \"outcome {id}\"\nstatus: {status}\nwork_type: feat\nspecs: []\ncreated: 2025-01-01\n---\n\n# {id}: outcome\n\n## Acceptance Criteria\n\n- AC-1 (must) one\n\n## Closeout\n\n"
            ),
        );
    }

    /// One commit that changes a file outside the records.
    fn work(&self, file: &str, message: &str) -> Oid {
        let text = format!("{message}\n{}\n", self.time.get());
        self.write(file, &text);
        self.commit_all(message)
    }

    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.root().join(path)).unwrap()
    }

    /// The listing of `main`, read as the default branch.
    fn listing(&self) -> Listing {
        let repo = Repository::open(self.root()).unwrap();
        list_at(&repo, "main", self.rev("main"), true).unwrap()
    }

    /// A finished record: one filled acceptance block that names `reviewed`
    /// and no open line.
    fn finish(&self, id: &str, reviewed: Oid) {
        let block = format!(
            "```yaml\nacceptance:\n  reviewed: {reviewed}\n  review: session:abc@sha256:00\n  criteria:\n    AC-1: verified | cargo test one\n    AC-2: verified | cargo test two\n  journey: none | no journey criterion\n  not_verified: none\n  follow_ups: none: nothing left\n  verdict: approved\n```"
        );
        self.task(id, "todo", &block);
    }

    /// A bare `origin` that holds `main`, fetched, so the default branch is
    /// found the way `codeflow work` finds it: `origin/main`.
    fn with_origin(&self) -> tempfile::TempDir {
        let origin = tempfile::tempdir().unwrap();
        let out = history::command()
            .args(["init", "-q", "--bare", "-b", "main"])
            .arg(origin.path())
            .output()
            .unwrap();
        assert!(out.status.success());
        self.git(&[
            "remote",
            "add",
            "origin",
            &origin.path().display().to_string(),
        ]);
        self.git(&["push", "-q", "origin", "main"]);
        self.git(&["fetch", "-q", "origin"]);
        origin
    }
}

fn ids(entries: &[super::record_match::Entry]) -> Vec<String> {
    entries.iter().map(|e| e.id.clone()).collect()
}

// ---------------------------------------------------------------------------
// Reading names.

#[test]
fn only_the_listed_forms_name_a_task() {
    assert_eq!(subject_ids("feat: thing (TSK-101) (#5)"), ["TSK-101"]);
    assert_eq!(
        subject_ids("feat: two (TSK-101, TSK-102)"),
        ["TSK-101", "TSK-102"]
    );
    assert!(subject_ids("fix: follow TSK-101 up").is_empty());
    assert!(subject_ids("fix: (see TSK-101)").is_empty());
    assert_eq!(
        line_ids("body\nTask: TSK-101\nrefs: TSK-102, EPC-003\n"),
        ["TSK-101", "TSK-102", "EPC-003"]
    );
    assert!(line_ids("we talked about TSK-101 today").is_empty());
    assert_eq!(
        merged_branch("Merge pull request #6 from owner/task/TSK-102-x").as_deref(),
        Some("task/TSK-102-x")
    );
    assert_eq!(
        merged_branch("Merge branch 'task/TSK-102-x' into integration/EPC-001-y").as_deref(),
        Some("task/TSK-102-x")
    );
    assert_eq!(pull_request("Merge pull request #6 from owner/x"), Some(6));
    assert_eq!(pull_request("feat: thing (TSK-101) (#55)"), Some(55));
    assert_eq!(pull_request("feat: thing (TSK-101)"), None);
}

#[test]
fn an_open_line_needs_known_criteria_and_a_reason() {
    let record = |closeout: &str| {
        format!("---\nid: TSK-100\n---\n\n## Acceptance Criteria\n\n- AC-1 (must) one\n- AC-2 (must) two\n\n## Closeout\n\n{closeout}\n")
    };
    assert_eq!(
        open_line(&record("- open: AC-2: the Windows run follows")),
        OpenLine::Valid {
            criteria: vec!["AC-2".into()],
            reason: "the Windows run follows".into()
        }
    );
    assert!(matches!(
        open_line(&record("Open: AC-1, AC-2: later")),
        OpenLine::Valid { .. }
    ));
    assert!(
        matches!(open_line(&record("- open: AC-2")), OpenLine::Invalid(p) if p.contains("reason"))
    );
    assert!(
        matches!(open_line(&record("- open: AC-2:   ")), OpenLine::Invalid(p) if p.contains("reason"))
    );
    assert!(
        matches!(open_line(&record("- open: AC-9: later")), OpenLine::Invalid(p) if p.contains("AC-9"))
    );
    assert!(matches!(
        open_line(&record("- open: : later")),
        OpenLine::Invalid(_)
    ));
    assert_eq!(open_line(&record("nothing here")), OpenLine::Absent);
    // One line per open criterion, the form the task-states program reads.
    assert_eq!(
        open_line(&record(
            "Open: AC-1: the review follows\nopen: AC-2: the review follows"
        )),
        OpenLine::Valid {
            criteria: vec!["AC-1".into(), "AC-2".into()],
            reason: "the review follows".into()
        }
    );
    // A bad line among good ones refuses the whole Closeout.
    assert!(matches!(
        open_line(&record("Open: AC-1: later\nOpen: AC-9: later")),
        OpenLine::Invalid(p) if p.contains("AC-9")
    ));
}

// ---------------------------------------------------------------------------
// The listing: each case finds the wrong state; nothing refuses.

#[test]
fn a_squash_merge_names_its_task_by_the_subject() {
    let repo = Repo::new();
    repo.task("TSK-101", "todo", "");
    repo.commit_all("docs(plan): file TSK-101");
    repo.work("src/a.rs", "feat: thing (TSK-101) (#5)");
    let listing = repo.listing();
    assert_eq!(ids(&listing.named), ["TSK-101"]);
    assert_eq!(listing.named[0].proof[0].pull_request, Some(5));
    assert!(!listing.clean());
}

#[test]
fn a_merge_commit_names_its_task_by_the_merged_branch() {
    let repo = Repo::new();
    repo.task("TSK-102", "todo", "");
    repo.commit_all("docs(plan): file the task");
    repo.git(&["switch", "-q", "-c", "task/TSK-102-x"]);
    repo.work("src/b.rs", "feat: the work");
    repo.git(&["switch", "-q", "main"]);
    repo.git(&[
        "merge",
        "-q",
        "--no-ff",
        "-m",
        "Merge pull request #6 from owner/task/TSK-102-x",
        "task/TSK-102-x",
    ]);
    let listing = repo.listing();
    assert_eq!(ids(&listing.named), ["TSK-102"]);
    let proof = &listing.named[0].proof[0];
    assert_eq!(proof.branch.as_deref(), Some("task/TSK-102-x"));
    assert_eq!(proof.pull_request, Some(6));
}

#[test]
fn a_plain_mention_and_a_records_only_commit_name_nothing() {
    let repo = Repo::new();
    repo.task("TSK-103", "todo", "");
    repo.task("TSK-104", "todo", "");
    repo.commit_all("docs(plan): file (TSK-103)");
    repo.work("src/c.rs", "fix: follow TSK-104 up");
    let listing = repo.listing();
    assert!(listing.named.is_empty(), "{listing:?}");
    // The same work named in brackets is found.
    repo.work("src/c.rs", "fix: the real work (TSK-104)");
    assert_eq!(ids(&repo.listing().named), ["TSK-104"]);
}

#[test]
fn a_reverted_commit_no_longer_counts_and_a_revert_of_it_counts_again() {
    let repo = Repo::new();
    repo.task("TSK-106", "todo", "");
    repo.commit_all("docs(plan): file it");
    let work = repo.work("src/d.rs", "feat: work (TSK-106)");
    repo.git(&["revert", "--no-edit", &work.to_string()]);
    assert!(repo.listing().named.is_empty());
    let revert = repo.head();
    repo.git(&["revert", "--no-edit", &revert.to_string()]);
    assert_eq!(ids(&repo.listing().named), ["TSK-106"]);
}

#[test]
fn the_open_lines_decide_between_a_line_reopening_and_partly_done() {
    let repo = Repo::new();
    repo.task("TSK-107", "todo", "");
    repo.commit_all("docs(plan): file it");
    repo.work("src/e.rs", "feat: work (TSK-107)");
    // Work merged, no finished record: one line, no change.
    let listing = repo.listing();
    assert_eq!(ids(&listing.named), ["TSK-107"]);
    assert!(listing.named[0]
        .problem
        .as_deref()
        .unwrap()
        .contains("close it or write what is open"));
    assert!(changes(&listing).is_empty());
    // Open lines: right as it is.
    repo.task("TSK-107", "todo", "- open: AC-2: the second half follows");
    repo.commit_all("docs(plan): say what stays open");
    let listing = repo.listing();
    assert!(listing.named.is_empty());
    assert_eq!(ids(&listing.partly_done), ["TSK-107"]);
    assert_eq!(listing.partly_done[0].open, ["AC-2"]);
    assert!(listing.clean());
    // Complete with an open line: work goes on, so it opens again.
    repo.task("TSK-107", "complete", "Open: AC-2: the second half follows");
    repo.commit_all("docs(plan): closed too early");
    let listing = repo.listing();
    assert_eq!(ids(&listing.to_reopen), ["TSK-107"]);
    assert_eq!(listing.to_reopen[0].open, ["AC-2"]);
    assert!(!listing.clean());
    // An open line that cannot be read is not decided.
    repo.task("TSK-107", "todo", "- open: AC-9: unknown");
    repo.commit_all("docs(plan): a bad line");
    let listing = repo.listing();
    assert_eq!(ids(&listing.undecided), ["TSK-107"]);
    assert!(listing.undecided[0]
        .problem
        .as_deref()
        .unwrap()
        .contains("AC-9"));
    assert!(changes(&listing).is_empty());
}

#[test]
fn a_cancelled_task_with_merged_work_is_not_listed() {
    let repo = Repo::new();
    repo.task(
        "TSK-108",
        "cancelled",
        "- cancelled: superseded\n- scope: elsewhere",
    );
    repo.task("TSK-109", "todo", "");
    repo.commit_all("docs(plan): file them");
    repo.work("src/f.rs", "feat: work (TSK-108)");
    repo.work("src/g.rs", "feat: work (TSK-109)");
    assert_eq!(ids(&repo.listing().named), ["TSK-109"]);
}

#[test]
fn a_renamed_record_is_found_by_its_front_matter() {
    let repo = Repo::new();
    repo.epic("EPC-001", "in_progress");
    repo.task("TSK-110", "todo", "- open: AC-1: later");
    repo.commit_all("docs(plan): file it");
    repo.work("src/h.rs", "feat: part (TSK-110)");
    repo.remove("project-management/tasks/TSK-110.md");
    repo.task_at(
        "project-management/epics/EPC-001/tasks/TSK-0110.md",
        "TSK-110",
        "todo",
        Some("EPC-001"),
        "- open: AC-1: later",
    );
    repo.commit_all("docs(plan): move the record");
    let listing = repo.listing();
    assert_eq!(ids(&listing.partly_done), ["TSK-110"], "{listing:?}");
    assert_eq!(
        listing.partly_done[0].path,
        "project-management/epics/EPC-001/tasks/TSK-0110.md"
    );
}

#[test]
fn a_shallow_clone_is_not_known_and_never_clean() {
    let repo = Repo::new();
    repo.task("TSK-111", "complete", "");
    repo.commit_all("docs(plan): file it");
    repo.work("src/i.rs", "feat: work (TSK-111)");
    let clone = tempfile::tempdir().unwrap();
    let url = format!("file://{}", repo.root().display());
    let out = history::command()
        .args(["clone", "-q", "--depth", "1", &url])
        .arg(clone.path().join("c"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let shallow = Repository::open(clone.path().join("c")).unwrap();
    let tip = shallow.head().unwrap().peel_to_commit().unwrap().id();
    let listing = list_at(&shallow, "main", tip, true).unwrap();
    assert!(!listing.known);
    assert!(!listing.clean());
    assert!(listing.not_known.unwrap().contains("shallow"));
}

#[test]
fn a_repository_without_tasks_has_nothing_to_list() {
    let repo = Repo::new();
    repo.work("src/j.rs", "feat: work (TSK-112)");
    assert!(repo.listing().clean());
    repo.task("TSK-112", "todo", "");
    repo.commit_all("docs(plan): records arrive");
    assert_eq!(ids(&repo.listing().named), ["TSK-112"]);
}

#[test]
fn an_epic_whose_tasks_are_all_closed_is_listed() {
    let repo = Repo::new();
    repo.epic("EPC-002", "in_progress");
    repo.task_at(
        "project-management/tasks/TSK-114.md",
        "TSK-114",
        "complete",
        Some("EPC-002"),
        "",
    );
    repo.commit_all("docs(plan): file them");
    let listing = repo.listing();
    assert_eq!(ids(&listing.to_close), ["EPC-002"]);
    assert_eq!(listing.to_close[0].kind, "epic");
    assert_eq!(listing.to_close[0].tasks, ["TSK-114"]);
}

#[test]
fn work_merged_only_into_a_line_is_its_own_group() {
    let repo = Repo::new();
    repo.task("TSK-115", "todo", "");
    repo.commit_all("docs(plan): file it");
    repo.git(&["switch", "-q", "-c", "integration/EPC-003-line"]);
    repo.git(&["switch", "-q", "-c", "task/TSK-115-x"]);
    repo.work("src/l.rs", "feat: the work");
    repo.git(&["switch", "-q", "integration/EPC-003-line"]);
    repo.git(&[
        "merge",
        "-q",
        "--no-ff",
        "-m",
        "Merge branch 'task/TSK-115-x' into integration/EPC-003-line",
        "task/TSK-115-x",
    ]);
    repo.git(&["switch", "-q", "main"]);
    let listing = repo.listing();
    assert!(listing.named.is_empty());
    assert_eq!(ids(&listing.line_only), ["TSK-115"]);
    assert_eq!(
        listing.line_only[0].line.as_deref(),
        Some("integration/EPC-003-line")
    );
}

// ---------------------------------------------------------------------------
// Point 1: a task closes by itself only when its record says it is finished
// and its reviewed commit is on the default branch.

/// A task branch with one change to `src/w.rs`, landed on `main` with a
/// merge commit; returns the reviewed branch tip and the landing merge.
fn land_a_change(repo: &Repo, id: &str) -> (Oid, Oid) {
    repo.write("src/w.rs", "before\n");
    repo.task(id, "todo", "");
    repo.commit_all("docs(plan): file the task");
    repo.git(&["switch", "-q", "-c", &format!("task/{id}-x")]);
    repo.write("src/w.rs", "reviewed\n");
    let reviewed = repo.commit_all("feat: the work");
    repo.git(&["switch", "-q", "main"]);
    repo.git(&[
        "merge",
        "-q",
        "--no-ff",
        "-m",
        &format!("Merge branch 'task/{id}-x'"),
        &format!("task/{id}-x"),
    ]);
    (reviewed, repo.head())
}

#[test]
fn a_finished_record_whose_reviewed_work_is_on_main_closes() {
    let repo = Repo::new();
    let (reviewed, landing) = land_a_change(&repo, "TSK-120");
    repo.finish("TSK-120", reviewed);
    repo.commit_all("docs(plan): finish the task");
    let listing = repo.listing();
    assert_eq!(ids(&listing.to_close), ["TSK-120"], "{listing:?}");
    let landed = listing.to_close[0].landed.clone().unwrap();
    assert_eq!(landed.reviewed, reviewed.to_string());
    assert_eq!(landed.commit, landing.to_string());
    let planned = changes(&listing);
    let written = write(repo.root(), "main", &planned);
    assert_eq!(
        written[0].path.as_deref(),
        Some("project-management/tasks/TSK-120.md"),
        "{written:?}"
    );
    let text = repo.read("project-management/tasks/TSK-120.md");
    assert!(text.contains("\nstatus: complete"), "{text}");
    assert!(
        text.contains(&format!("- landed: {landing} on main, {}", landed.day)),
        "{text}"
    );
    repo.commit_all("docs(plan): the states");
    assert!(repo.listing().clean(), "{:?}", repo.listing());
}

#[test]
fn named_work_without_a_finished_record_changes_no_state() {
    let repo = Repo::new();
    land_a_change(&repo, "TSK-121");
    let listing = repo.listing();
    assert_eq!(ids(&listing.named), ["TSK-121"]);
    assert!(listing.named[0]
        .problem
        .as_deref()
        .unwrap()
        .contains("work that names it is on main; close it or write what is open"));
    assert!(changes(&listing).is_empty());
}

#[test]
fn a_finished_record_off_the_default_branch_does_not_close() {
    let repo = Repo::new();
    let (reviewed, _) = land_a_change(&repo, "TSK-122");
    repo.finish("TSK-122", reviewed);
    repo.commit_all("docs(plan): finish the task");
    let git = Repository::open(repo.root()).unwrap();
    let listing = list_at(&git, "main", repo.rev("main"), false).unwrap();
    assert!(listing.to_close.is_empty(), "{listing:?}");
    assert_eq!(ids(&listing.named), ["TSK-122"]);
    assert!(changes(&listing).is_empty());
}

#[test]
fn a_finished_record_whose_reviewed_commit_is_not_on_main_does_not_close() {
    let repo = Repo::new();
    repo.task("TSK-123", "todo", "");
    repo.commit_all("docs(plan): file it");
    repo.git(&["switch", "-q", "-c", "task/TSK-123-x"]);
    let reviewed = repo.work("src/o.rs", "feat: unlanded work");
    repo.git(&["switch", "-q", "main"]);
    repo.finish("TSK-123", reviewed);
    repo.commit_all("docs(plan): finished too early");
    let listing = repo.listing();
    assert_eq!(ids(&listing.named), ["TSK-123"], "{listing:?}");
    assert!(listing.named[0]
        .problem
        .as_deref()
        .unwrap()
        .contains("is not on main"));
}

// ---------------------------------------------------------------------------
// Point 2: a change taken back under an ordinary title does not count.

#[test]
fn a_change_taken_back_under_an_ordinary_title_is_only_a_line() {
    let repo = Repo::new();
    let (reviewed, _) = land_a_change(&repo, "TSK-124");
    repo.finish("TSK-124", reviewed);
    repo.commit_all("docs(plan): finish the task");
    // Taken back by hand, under a title that says nothing about it.
    repo.write("src/w.rs", "before\n");
    repo.commit_all("chore: tidy");
    let listing = repo.listing();
    assert!(listing.to_close.is_empty(), "{listing:?}");
    assert_eq!(ids(&listing.named), ["TSK-124"]);
    assert!(listing.named[0]
        .problem
        .as_deref()
        .unwrap()
        .contains("its change to src/w.rs is no longer on main"));
}

#[test]
fn a_newer_version_of_the_reviewed_change_still_counts() {
    let repo = Repo::new();
    let (reviewed, _) = land_a_change(&repo, "TSK-125");
    repo.finish("TSK-125", reviewed);
    repo.commit_all("docs(plan): finish the task");
    repo.write("src/w.rs", "reviewed, then improved\n");
    repo.commit_all("feat: improve it");
    assert_eq!(ids(&repo.listing().to_close), ["TSK-125"]);
}

// ---------------------------------------------------------------------------
// Point 3: a commit that does not exist is never accepted.

#[test]
fn a_reviewed_commit_that_does_not_exist_does_not_close() {
    let repo = Repo::new();
    land_a_change(&repo, "TSK-126");
    repo.finish("TSK-126", Oid::from_str(&"b".repeat(40)).unwrap());
    repo.commit_all("docs(plan): a made-up review");
    let listing = repo.listing();
    assert!(listing.to_close.is_empty(), "{listing:?}");
    assert!(listing.named[0]
        .problem
        .as_deref()
        .unwrap()
        .contains("is not in this repository"));
}

// ---------------------------------------------------------------------------
// Point 4: a decision from an older state is never written onto a newer
// file.

#[test]
fn a_record_changed_after_the_listing_is_decided_again() {
    let repo = Repo::new();
    let (reviewed, _) = land_a_change(&repo, "TSK-127");
    repo.finish("TSK-127", reviewed);
    repo.commit_all("docs(plan): finish the task");
    let planned = changes(&repo.listing());
    // Someone writes what stays open after the listing was read.
    let path = "project-management/tasks/TSK-127.md";
    let newer = repo
        .read(path)
        .replace("```yaml", "Open: AC-2: the Windows run follows\n\n```yaml");
    repo.write(path, &newer);
    let written = write(repo.root(), "main", &planned);
    assert!(written[0].path.is_none(), "{written:?}");
    assert!(
        written[0].line.contains("says now what stays open"),
        "{written:?}"
    );
    assert_eq!(repo.read(path), newer);
}

#[test]
fn a_file_changed_before_the_rename_is_not_replaced() {
    let repo = Repo::new();
    let path = "project-management/tasks/TSK-128.md";
    repo.task("TSK-128", "todo", "");
    let read = repo.read(path);
    let digest = sha2::Sha256::digest(read.as_bytes());
    repo.task("TSK-128", "todo", "- open: AC-1: written meanwhile");
    let result = super::status_verb::replace_if_unchanged(
        repo.root(),
        path,
        digest.as_slice(),
        "replaced\n",
    );
    assert!(
        matches!(result, Err(super::status_verb::VerbError::Concurrent(_))),
        "{result:?}"
    );
    assert!(repo.read(path).contains("written meanwhile"));
}

// ---------------------------------------------------------------------------
// Point 5: an epic closes only after its tasks read back closed.

#[test]
fn an_epic_is_not_written_when_its_last_task_was_not() {
    let repo = Repo::new();
    repo.epic("EPC-004", "in_progress");
    repo.write("src/w.rs", "before\n");
    repo.task_at(
        "project-management/tasks/TSK-129.md",
        "TSK-129",
        "todo",
        Some("EPC-004"),
        "",
    );
    repo.commit_all("docs(plan): file them");
    repo.git(&["switch", "-q", "-c", "task/TSK-129-x"]);
    repo.write("src/w.rs", "reviewed\n");
    let reviewed = repo.commit_all("feat: the work");
    repo.git(&["switch", "-q", "main"]);
    repo.git(&["merge", "-q", "--no-ff", "--no-edit", "task/TSK-129-x"]);
    let block = repo.read("project-management/tasks/TSK-129.md");
    repo.finish("TSK-129", reviewed);
    let finished = repo.read("project-management/tasks/TSK-129.md").replace(
        "epic_id: null\nstandalone_reason: \"a test task\"\n",
        "epic_id: EPC-004\nstandalone_reason: null\n",
    );
    assert_ne!(block, finished);
    repo.write("project-management/tasks/TSK-129.md", &finished);
    repo.commit_all("docs(plan): finish the task");
    let planned = changes(&repo.listing());
    let shown: Vec<&str> = planned.iter().map(Change::id).collect();
    assert_eq!(shown, ["TSK-129", "EPC-004"], "{planned:?}");
    // The task's write fails: its record changed to say what stays open.
    let path = "project-management/tasks/TSK-129.md";
    let newer = repo
        .read(path)
        .replace("```yaml", "Open: AC-1: one more step\n\n```yaml");
    repo.write(path, &newer);
    let written = write(repo.root(), "main", &planned);
    assert!(written.iter().all(|w| w.path.is_none()), "{written:?}");
    let epic_line = &written[1].line;
    assert!(
        epic_line.contains("its task TSK-129 is still todo"),
        "{epic_line}"
    );
    assert!(repo
        .read("project-management/epics/EPC-004.md")
        .contains("\nstatus: in_progress\n"));
}

#[test]
fn a_complete_task_whose_work_goes_on_opens_again() {
    let repo = Repo::new();
    repo.task("TSK-131", "complete", "Open: AC-2: the Windows run follows");
    repo.commit_all("docs(plan): file it");
    let planned = changes(&repo.listing());
    assert!(
        matches!(planned.as_slice(), [Change::ReopenTask { id, .. }] if id == "TSK-131"),
        "{planned:?}"
    );
    let written = write(repo.root(), "main", &planned);
    assert!(written[0].path.is_some(), "{written:?}");
    let text = repo.read("project-management/tasks/TSK-131.md");
    assert!(text.contains("\nstatus: todo"), "{text}");
    assert!(
        text.contains("Open: AC-2: the Windows run follows"),
        "{text}"
    );
}

// ---------------------------------------------------------------------------
// The last round: a deleted file, the whole reopen decision, the task's own
// commit, and the record's uid.

#[test]
fn a_file_the_task_changed_that_is_gone_from_main_is_only_a_line() {
    let repo = Repo::new();
    let (reviewed, _) = land_a_change(&repo, "TSK-150");
    repo.finish("TSK-150", reviewed);
    repo.commit_all("docs(plan): finish the task");
    repo.remove("src/w.rs");
    repo.commit_all("chore: tidy");
    let listing = repo.listing();
    assert!(listing.to_close.is_empty(), "{listing:?}");
    assert_eq!(ids(&listing.named), ["TSK-150"]);
    assert!(
        listing.named[0]
            .problem
            .as_deref()
            .unwrap()
            .contains("its file src/w.rs is gone from main"),
        "{listing:?}"
    );
}

#[test]
fn a_file_the_reviewed_change_deleted_still_counts_while_it_is_gone() {
    let repo = Repo::new();
    repo.write("src/d.rs", "old\n");
    repo.task("TSK-151", "todo", "");
    repo.commit_all("docs(plan): file the task");
    repo.git(&["switch", "-q", "-c", "task/TSK-151-x"]);
    repo.remove("src/d.rs");
    let reviewed = repo.commit_all("refactor: drop the old file");
    repo.git(&["switch", "-q", "main"]);
    repo.git(&["merge", "-q", "--no-ff", "--no-edit", "task/TSK-151-x"]);
    repo.finish("TSK-151", reviewed);
    repo.commit_all("docs(plan): finish the task");
    assert_eq!(ids(&repo.listing().to_close), ["TSK-151"]);
}

#[test]
fn a_reopen_takes_its_whole_decision_from_the_file_it_writes() {
    let repo = Repo::new();
    let path = "project-management/tasks/TSK-152.md";
    repo.task("TSK-152", "complete", "Open: AC-2: the Windows run follows");
    repo.commit_all("docs(plan): file it");
    let planned = changes(&repo.listing());
    // After the listing, the open line names another criterion and reason.
    repo.task("TSK-152", "complete", "Open: AC-1: the docs follow");
    let written = write(repo.root(), "main", &planned);
    assert_eq!(written[0].path.as_deref(), Some(path), "{written:?}");
    assert!(
        written[0]
            .line
            .contains("decided from its record as it reads now: work goes on for AC-1"),
        "{written:?}"
    );
    let text = repo.read(path);
    assert!(text.contains("\nstatus: todo"), "{text}");
    assert!(
        text.contains("work goes on for AC-1: the docs follow"),
        "{text}"
    );
    assert!(!text.contains("work goes on for AC-2"), "{text}");
}

#[test]
fn a_status_verb_with_an_older_read_writes_nothing() {
    let repo = Repo::new();
    let path = "project-management/tasks/TSK-153.md";
    repo.task("TSK-153", "complete", "Open: AC-2: the Windows run follows");
    let digest = sha2::Sha256::digest(repo.read(path).as_bytes());
    repo.task("TSK-153", "complete", "Open: AC-1: the docs follow");
    let newer = repo.read(path);
    let reopen = super::status_verb::StatusChange {
        target: "todo".into(),
        reason: Some("work goes on for AC-2: the Windows run follows".into()),
        ..super::status_verb::StatusChange::default()
    };
    let result = super::status_verb::set_status_expecting(
        repo.root(),
        super::work_start::RecordKind::Task,
        "TSK-153",
        &reopen,
        &super::status_verb::Expected {
            path,
            digest: digest.as_slice(),
        },
    );
    assert!(
        matches!(result, Err(super::status_verb::VerbError::Concurrent(_))),
        "{result:?}"
    );
    assert_eq!(repo.read(path), newer);
}

#[test]
fn a_finished_record_pointing_at_an_unrelated_commit_does_not_close() {
    let repo = Repo::new();
    repo.task("TSK-154", "todo", "");
    repo.commit_all("docs(plan): file it");
    let unrelated = repo.work("src/o.rs", "feat: other work");
    repo.finish("TSK-154", unrelated);
    repo.commit_all("docs(plan): borrow a commit");
    let listing = repo.listing();
    assert!(listing.to_close.is_empty(), "{listing:?}");
    assert_eq!(ids(&listing.named), ["TSK-154"]);
    assert!(
        listing.named[0]
            .problem
            .as_deref()
            .unwrap()
            .contains("does not name it and changes none of its deliverables"),
        "{listing:?}"
    );
}

#[test]
fn a_commit_that_changes_only_records_is_never_the_work() {
    let repo = Repo::new();
    repo.task("TSK-155", "todo", "");
    repo.commit_all("docs(plan): file it");
    repo.task("TSK-155", "todo", "notes");
    let records_only = repo.commit_all("docs(plan): notes (TSK-155)");
    repo.finish("TSK-155", records_only);
    repo.commit_all("docs(plan): finish it");
    let listing = repo.listing();
    assert!(listing.to_close.is_empty(), "{listing:?}");
    assert!(
        listing.named[0]
            .problem
            .as_deref()
            .unwrap()
            .contains("changes only records"),
        "{listing:?}"
    );
}

#[test]
fn a_commit_that_changes_a_named_deliverable_is_the_work() {
    let repo = Repo::new();
    let path = "project-management/tasks/TSK-156.md";
    repo.task("TSK-156", "todo", "");
    repo.commit_all("docs(plan): file it");
    let work = repo.work("src/o.rs", "feat: the parser");
    repo.finish("TSK-156", work);
    let text = repo.read(path).replace(
        "## Closeout",
        "## Deliverables\n\n- `src/o.rs`\n\n## Closeout",
    );
    repo.write(path, &text);
    repo.commit_all("docs(plan): finish it");
    assert_eq!(ids(&repo.listing().to_close), ["TSK-156"]);
}

#[test]
fn a_record_with_another_uid_than_the_listing_read_is_not_written() {
    let repo = Repo::new();
    let path = "project-management/tasks/TSK-157.md";
    let (reviewed, _) = land_a_change(&repo, "TSK-157");
    repo.finish("TSK-157", reviewed);
    repo.commit_all("docs(plan): finish the task");
    let planned = changes(&repo.listing());
    assert_eq!(planned.len(), 1, "{planned:?}");
    let other = repo.read(path).replace(
        "id: TSK-157\n",
        "id: TSK-157\nuid: 34a30fd2-b96d-4f91-afa0-ad2be74fe818\n",
    );
    repo.write(path, &other);
    let written = write(repo.root(), "main", &planned);
    assert!(written[0].path.is_none(), "{written:?}");
    assert!(
        written[0].line.contains("carries another uid"),
        "{written:?}"
    );
    assert_eq!(repo.read(path), other);
}

// ---------------------------------------------------------------------------
// Point 6 and the real default branch: the landing hooks only name.

#[test]
fn a_landing_on_the_real_main_names_its_task_and_writes_nothing() {
    let repo = Repo::new();
    repo.task("TSK-140", "todo", "");
    repo.task("TSK-141", "todo", "- open: AC-2: part two follows");
    repo.commit_all("docs(plan): file them");
    let _origin = repo.with_origin();
    repo.git(&["switch", "-q", "-c", "task/TSK-140-x"]);
    repo.work("src/o.rs", "feat: the work");
    repo.work("src/p.rs", "feat: part one (TSK-141)");
    repo.git(&["switch", "-q", "main"]);
    repo.git(&["merge", "-q", "--no-ff", "--no-commit", "task/TSK-140-x"]);
    let staged_before = repo.git(&["diff", "--cached", "--name-only"]);
    let merge = merge_in_progress(repo.root(), None).unwrap().unwrap();
    assert_eq!(merge.names, ["task/TSK-140-x"]);
    // The default branch is found as `codeflow work` finds it (origin/main).
    let lines = landing_notes(repo.root(), &merge).unwrap().unwrap();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].starts_with("TSK-140: work that names it lands on main"));
    // Nothing written, nothing staged.
    assert_eq!(
        repo.git(&["diff", "--cached", "--name-only"]),
        staged_before
    );
    assert!(repo.git(&["diff", "--name-only"]).is_empty());
    assert!(repo
        .read("project-management/tasks/TSK-140.md")
        .contains("\nstatus: todo\n"));
}

#[test]
fn work_settle_closes_only_on_the_real_default_branch() {
    let repo = Repo::new();
    let (reviewed, _) = land_a_change(&repo, "TSK-142");
    repo.finish("TSK-142", reviewed);
    repo.commit_all("docs(plan): finish the task");
    let _origin = repo.with_origin();
    let on_main = list(repo.root(), None).unwrap().unwrap();
    assert!(on_main.on_default);
    assert_eq!(ids(&on_main.to_close), ["TSK-142"]);
    // A branch that only holds the same commits is not the default branch
    // once it moves on.
    repo.git(&["switch", "-q", "-c", "feat/elsewhere"]);
    repo.work("src/q.rs", "feat: other work");
    let elsewhere = list(repo.root(), None).unwrap().unwrap();
    assert!(!elsewhere.on_default);
    assert!(elsewhere.to_close.is_empty(), "{elsewhere:?}");
}

#[test]
fn an_automatic_merge_names_its_heads_through_the_reflog_action() {
    let repo = Repo::new();
    repo.git(&["switch", "-q", "-c", "task/TSK-143-y"]);
    let tip = repo.work("src/q.rs", "feat: the work");
    repo.git(&["switch", "-q", "main"]);
    assert!(merge_in_progress(repo.root(), None).unwrap().is_none());
    let merge = merge_in_progress(repo.root(), Some("merge task/TSK-143-y"))
        .unwrap()
        .unwrap();
    assert_eq!(merge.heads, [tip]);
    assert_eq!(merge.names, ["task/TSK-143-y"]);
    assert!(merge_in_progress(repo.root(), Some("commit (amend)"))
        .unwrap()
        .is_none());
}

#[test]
fn a_merge_into_a_task_branch_names_nothing() {
    let repo = Repo::new();
    repo.task("TSK-144", "todo", "");
    repo.commit_all("docs(plan): file it");
    repo.git(&["switch", "-q", "-c", "task/TSK-144-z"]);
    repo.git(&["switch", "-q", "-c", "side"]);
    repo.work("src/r.rs", "feat: side work (TSK-144)");
    repo.git(&["switch", "-q", "task/TSK-144-z"]);
    repo.git(&["merge", "-q", "--no-ff", "--no-commit", "side"]);
    let merge = merge_in_progress(repo.root(), None).unwrap().unwrap();
    assert!(landing_notes(repo.root(), &merge).unwrap().is_none());
}

#[test]
fn a_main_sync_landed_on_a_line_names_nothing_of_main() {
    let repo = Repo::new();
    repo.task("TSK-130", "todo", "");
    repo.task("TSK-132", "todo", "- open: AC-1: more follows");
    repo.commit_all("docs(plan): file them");
    repo.git(&["switch", "-q", "-c", "integration/EPC-005-line"]);
    repo.git(&["switch", "-q", "main"]);
    repo.work("src/w.rs", "feat: main work (TSK-130)");
    repo.git(&[
        "switch",
        "-q",
        "-c",
        "task/TSK-132-sync",
        "integration/EPC-005-line",
    ]);
    repo.git(&["merge", "-q", "--no-edit", "main"]);
    repo.work("src/x.rs", "feat: line work");
    repo.git(&["switch", "-q", "integration/EPC-005-line"]);
    repo.git(&["merge", "-q", "--no-ff", "--no-commit", "task/TSK-132-sync"]);
    let merge = merge_in_progress(repo.root(), None).unwrap().unwrap();
    let lines = landing_notes(repo.root(), &merge).unwrap().unwrap();
    assert!(lines.iter().all(|l| !l.starts_with("TSK-130")), "{lines:?}");
}

/// The listing on 1,000 records and a few thousand commits. Run with
/// `--ignored --nocapture` to print the time.
#[test]
#[ignore = "measurement"]
fn the_listing_on_a_thousand_records_is_quick() {
    let repo = Repo::new();
    for n in 0..1000 {
        let status = if n % 3 == 0 { "todo" } else { "complete" };
        repo.task(&format!("TSK-{:04}", 1000 + n), status, "");
    }
    repo.commit_all("docs(plan): a thousand records");
    // One fast-import stream of 3,000 commits, each naming a task.
    let mut stream = String::new();
    let main = repo.rev("main");
    for n in 0..3000 {
        let id = 1000 + n % 1000;
        let message = format!("feat: work {n} (TSK-{id:04})");
        let _ = writeln!(
            stream,
            "commit refs/heads/main\ncommitter T <t@example.com> {} +0000\ndata {}\n{}",
            1_790_100_000 + n,
            message.len(),
            message
        );
        if n == 0 {
            let _ = writeln!(stream, "from {main}");
        }
        let body = format!("{n}\n");
        let _ = writeln!(
            stream,
            "M 100644 inline src/f{}.rs\ndata {}\n{}",
            n % 50,
            body.len(),
            body
        );
    }
    let mut child = history::command()
        .arg("-C")
        .arg(repo.root())
        .args(["fast-import", "--quiet", "--force"])
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    {
        use std::io::Write;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(stream.as_bytes())
            .unwrap();
    }
    assert!(child.wait().unwrap().success());
    let started = std::time::Instant::now();
    let listing = repo.listing();
    let elapsed = started.elapsed();
    eprintln!(
        "listing: {} named of 1000 records over 3001 commits in {elapsed:?}",
        listing.named.len()
    );
    assert_eq!(listing.named.len(), 334);
    assert!(elapsed < std::time::Duration::from_secs(1), "{elapsed:?}");
}
