//! A squashed landing carries a review only when it carries exactly the
//! reviewed change (TSK-1859, squash part).

use std::cell::Cell;
use std::fs;
use std::path::Path;

use git2::{Oid, Repository};

use super::squash_landing::squash_landing;
use super::{Landing, RunBases};
use crate::git::GitName;
use crate::workgraph::history;
use crate::workgraph::lifecycle::RecordView;
use crate::workgraph::work_start::RecordKind;

const RECORD: &str = "project-management/tasks/TSK-200.md";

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
        ] {
            repo.git(args);
        }
        repo.write(RECORD, &record("todo"));
        repo.write("src/a.rs", "fn a() {}\n");
        repo.write("src/b.rs", "fn b() {}\n");
        repo.commit("docs(plan): file TSK-200");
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

    fn commit(&self, message: &str) -> Oid {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", message]);
        Oid::from_str(&self.git(&["rev-parse", "HEAD"])).unwrap()
    }

    /// The reviewed branch: `src/a.rs` changed on `task/TSK-200-x`.
    fn reviewed_branch(&self) -> Oid {
        self.git(&["switch", "-q", "-c", "task/TSK-200-x"]);
        self.write("src/a.rs", "fn a() { reviewed(); }\n");
        let reviewed = self.commit("feat: the reviewed change");
        self.git(&["switch", "-q", "main"]);
        reviewed
    }

    /// Bind the completion made in the working tree over `main`.
    fn bind(&self, reviewed: Oid) -> Option<Result<super::CompletionProof, String>> {
        let repo = Repository::open(self.root()).unwrap();
        let head = repo.head().unwrap().peel_to_commit().unwrap().id();
        let task = RecordView::parse(RecordKind::Task, RECORD, &record("complete")).unwrap();
        let changed = [GitName::from_text(RECORD)];
        let tips = RunBases::new([head]).stacking();
        squash_landing(
            &repo,
            &task,
            Landing::Worktree {
                head,
                changed: &changed,
            },
            reviewed,
            &tips,
        )
    }
}

fn record(status: &str) -> String {
    format!(
        "---\nid: TSK-200\nepic_id: null\nstandalone_reason: \"a test\"\ntitle: \"work\"\nstatus: {status}\nwork_type: feat\nspecs: []\ndepends_on: []\nintegration_target: main\ncreated: 2026-12-27\n---\n\n# TSK-200: work\n\n## Acceptance Criteria\n\n- AC-1 (must) a works\n\n## Closeout\n"
    )
}

#[test]
fn a_squash_with_the_reviewed_content_carries_the_review() {
    let repo = Repo::new();
    let reviewed = repo.reviewed_branch();
    repo.write("src/b.rs", "fn b() { other(); }\n");
    repo.commit("feat: other work (#9)");
    repo.write("src/a.rs", "fn a() { reviewed(); }\n");
    let squash = repo.commit("feat: a (TSK-200) (#10)");
    let proof = repo.bind(reviewed).expect("a landing").expect("bound");
    assert_eq!(proof.landing_merge, Some(squash));
    assert_eq!(proof.reviewed, reviewed);
}

#[test]
fn a_squash_with_one_changed_file_is_refused_and_names_it() {
    let repo = Repo::new();
    let reviewed = repo.reviewed_branch();
    repo.write("src/a.rs", "fn a() { not_what_was_reviewed(); }\n");
    repo.commit("feat: a (TSK-200) (#10)");
    let refusal = repo.bind(reviewed).expect("a landing").unwrap_err();
    assert!(refusal.contains("src/a.rs"), "{refusal}");
    assert!(
        refusal.contains("differs from the reviewed commit"),
        "{refusal}"
    );
}

#[test]
fn a_squash_that_adds_an_unreviewed_file_is_refused() {
    let repo = Repo::new();
    let reviewed = repo.reviewed_branch();
    repo.write("src/a.rs", "fn a() { reviewed(); }\n");
    repo.write("src/c.rs", "fn c() {}\n");
    repo.commit("feat: a (TSK-200) (#10)");
    let refusal = repo.bind(reviewed).expect("a landing").unwrap_err();
    assert!(refusal.contains("src/c.rs"), "{refusal}");
}

#[test]
fn a_review_of_the_landed_commit_carries_itself() {
    let repo = Repo::new();
    repo.write("src/a.rs", "fn a() { reviewed(); }\n");
    let landed = repo.commit("feat: a (TSK-200) (#10)");
    repo.write("src/b.rs", "fn b() { later(); }\n");
    repo.commit("feat: later work (TSK-201) (#11)");
    let proof = repo.bind(landed).expect("a landing").expect("bound");
    assert_eq!(proof.landing_merge, Some(landed));
}

#[test]
fn a_later_commit_of_another_task_does_not_reopen_it() {
    let repo = Repo::new();
    let reviewed = repo.reviewed_branch();
    repo.write("src/a.rs", "fn a() { reviewed(); }\n");
    repo.commit("feat: a (TSK-200) (#10)");
    // Another task changes the same file afterwards.
    repo.write("src/a.rs", "fn a() { reviewed(); and_more(); }\n");
    repo.commit("feat: more (TSK-201) (#11)");
    assert!(repo.bind(reviewed).expect("a landing").is_ok());
}

#[test]
fn a_direct_commit_after_the_landing_is_refused() {
    let repo = Repo::new();
    let reviewed = repo.reviewed_branch();
    repo.write("src/a.rs", "fn a() { reviewed(); }\n");
    repo.commit("feat: a (TSK-200) (#10)");
    repo.write("src/b.rs", "fn b() { unreviewed(); }\n");
    repo.commit("fix: a direct change");
    let refusal = repo.bind(reviewed).expect("a landing").unwrap_err();
    assert!(refusal.contains("src/b.rs"), "{refusal}");
}

#[test]
fn a_commit_that_names_no_request_is_no_landing() {
    let repo = Repo::new();
    let reviewed = repo.reviewed_branch();
    repo.write("src/a.rs", "fn a() { reviewed(); }\n");
    repo.commit("feat: a copied by hand (TSK-200)");
    assert!(repo.bind(reviewed).is_none());
}

// ---------------------------------------------------------------------------
// Planning records changed after the review (TSK-1859, third case).

#[test]
fn only_other_records_changed_after_the_review_passes() {
    let repo = Repo::new();
    repo.write("src/a.rs", "fn a() { reviewed(); }\n");
    let reviewed = repo.commit("feat: the reviewed change");
    repo.write(
        "project-management/tasks/TSK-201.md",
        "another task's record\n",
    );
    repo.write("project-management/epics/EPC-009.md", "an epic's record\n");
    let head = repo.commit("docs(plan): other records move on");
    let git = Repository::open(repo.root()).unwrap();
    let completed = record("complete");
    assert_eq!(
        super::later_change(&git, RECORD, &completed, reviewed, head, &[reviewed]),
        None
    );
}

#[test]
fn a_program_file_changed_after_the_review_is_refused() {
    let repo = Repo::new();
    repo.write("src/a.rs", "fn a() { reviewed(); }\n");
    let reviewed = repo.commit("feat: the reviewed change");
    repo.write(
        "project-management/tasks/TSK-201.md",
        "another task's record\n",
    );
    repo.write("src/a.rs", "fn a() { unreviewed(); }\n");
    let head = repo.commit("feat: a later change");
    let git = Repository::open(repo.root()).unwrap();
    let completed = record("complete");
    let found = super::later_change(&git, RECORD, &completed, reviewed, head, &[reviewed]);
    assert_eq!(found.as_deref(), Some("src/a.rs changed"));
}
