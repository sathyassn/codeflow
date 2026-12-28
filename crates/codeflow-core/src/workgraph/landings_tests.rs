//! The shared landing reads give the one-tip answers, and read each thing
//! once. Both halves run the reads as they were before (`ONE_BY_ONE`) beside
//! the shared ones, on made-up repositories.
use std::cell::Cell;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use git2::{Oid, Repository};

use super::super::readiness::{backlog, backlog_to_show, landed, target_tasks, State, SPAWNS};
use super::super::work_start::{
    kept_records, records_from_tree, records_once, OPENED_BLOBS, RECORD_PARSES,
};
use super::{history, parse_raw, Landings};

thread_local! {
    /// Read as before the shared reads: one branch and one record at a time.
    pub(super) static ONE_BY_ONE: Cell<bool> = const { Cell::new(false) };
}

/// `read` with the reads as they were before.
fn as_before<T>(read: impl FnOnce() -> T) -> T {
    ONE_BY_ONE.with(|on| on.set(true));
    let out = read();
    ONE_BY_ONE.with(|on| on.set(false));
    out
}

fn git_at(root: &Path, time: i64, args: &[&str]) -> String {
    let out = history::command()
        .arg("-C")
        .arg(root)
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

const START: i64 = 1_790_000_000;

/// A repository whose commits are a minute apart.
struct Fixture {
    dir: tempfile::TempDir,
    time: Cell<i64>,
}

impl Fixture {
    fn new() -> Self {
        let fixture = Self {
            dir: tempfile::tempdir().unwrap(),
            time: Cell::new(START),
        };
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.email", "test@example.com"],
            &["config", "user.name", "Test"],
            &["config", "commit.gpgsign", "false"],
            &["config", "core.autocrlf", "false"],
            &["config", "gc.auto", "0"],
        ] {
            fixture.git(args);
        }
        fixture.write(
            "project-management/epics/EPC-001.md",
            "---\nid: EPC-001\ntitle: outcome\nstatus: in_progress\nwork_type: feat\nspecs: []\ncreated: 2026-09-27\n---\n",
        );
        fixture
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    fn git(&self, args: &[&str]) -> String {
        self.time.set(self.time.get() + 60);
        git_at(self.root(), self.time.get(), args)
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.root().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn task(&self, id: &str, target: &str, deps: &str) {
        self.write(
            &format!("project-management/tasks/{id}.md"),
            &format!(
                "---\nid: {id}\nepic_id: EPC-001\nstandalone_reason: null\nintegration_target: {target}\ntitle: \"work {id}\"\nstatus: todo\nwork_type: feat\nspecs: []\ndepends_on: {deps}\ncreated: 2026-09-27\n---\n\n# {id}\n"
            ),
        );
    }

    fn commit(&self, path: &str, text: &str) -> String {
        self.write(path, text);
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", path]);
        self.git(&["rev-parse", "HEAD"])
    }

    /// A new branch from `from` with one commit per path.
    fn branch(&self, name: &str, from: &str, paths: &[&str]) -> Vec<String> {
        self.git(&["switch", "-q", "-c", name, from]);
        paths
            .iter()
            .map(|path| self.commit(path, &format!("{name} {path}\n")))
            .collect()
    }

    /// The shown backlog's whole answer, or its error.
    fn answer(&self) -> String {
        format!("{:#?}", backlog_to_show(self.root()))
    }

    /// The shared reads answer as the reads before did, for the backlog and
    /// for the session start text.
    fn assert_same(&self, case: &str) {
        let before = as_before(|| self.answer());
        assert_eq!(self.answer(), before, "{case}: shown backlog");
        let own = format!("{:#?}", backlog(self.root()));
        assert_eq!(own, before, "{case}: backlog");
        let text = || crate::hooks::orient::generate(self.root()).into_string();
        let before = as_before(text);
        assert_eq!(text(), before, "{case}: session start text");
    }

    fn state(&self, id: &str) -> State {
        let backlog = backlog(self.root()).unwrap();
        let entry = backlog.entries.iter().find(|entry| entry.task_id == id);
        entry.unwrap_or_else(|| panic!("no {id}")).state
    }

    /// Take a loose object away while `check` runs.
    fn without_object(&self, id: &str, check: impl FnOnce()) {
        let path = self
            .root()
            .join(".git/objects")
            .join(&id[..2])
            .join(&id[2..]);
        let aside = self.dir.path().join(".git/aside");
        fs::rename(&path, &aside).unwrap();
        check();
        fs::rename(&aside, &path).unwrap();
    }

    /// Put `text` at `path` under `.git` while `check` runs.
    fn with_git_file(&self, path: &str, text: &str, check: impl FnOnce()) {
        let path = self.root().join(".git").join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        check();
        fs::remove_file(&path).unwrap();
    }
}

const LINE: &str = "integration/EPC-001-line";

/// One branch per way a branch can stand to its target.
fn every_case() -> Fixture {
    let f = Fixture::new();
    for n in 1..=14 {
        f.task(&format!("TSK-{n:03}"), "main", "[]");
    }
    f.task("TSK-020", LINE, "[]");
    f.task("TSK-021", LINE, "[]");
    f.task("TSK-022", "main", "[TSK-020]");
    f.write("a b", "space\n");
    f.write("run.sh", "echo run\n");
    f.commit("base.txt", "base\n");
    let base = f.git(&["rev-parse", "HEAD"]);

    let squashed = f.branch("task/TSK-001-squashed", "main", &["squashed.txt"]);
    let rebuilt = f.branch("task/TSK-002-rebuilt", "main", &["r1.txt", "r2.txt"]);
    let part = f.branch("task/TSK-003-part", "main", &["p1.txt", "p2.txt"]);
    f.branch("task/TSK-004-merged", "main", &["merged.txt"]);
    f.branch("task/TSK-005-open", "main", &["open.txt"]);
    f.branch("task/TSK-006-merge-inside", "main", &["inside.txt"]);
    f.git(&[
        "merge",
        "-q",
        "--no-ff",
        "-m",
        "inside",
        "task/TSK-005-open",
    ]);
    f.branch("task/TSK-007-empty", "main", &[]);
    f.git(&["commit", "-q", "--allow-empty", "-m", "empty"]);
    // The path main changes too, by another change.
    f.branch("task/TSK-008-same-path", "main", &["squashed.txt"]);
    let spaced = f.branch("task/TSK-009-spaced", "main", &["a b"]);
    f.git(&["switch", "-q", "-c", "task/TSK-010-mode", "main"]);
    f.git(&["update-index", "--chmod=+x", "run.sh"]);
    f.git(&["commit", "-q", "-m", "mode"]);
    let mode = f.git(&["rev-parse", "HEAD"]);
    f.git(&["config", "core.fileMode", "false"]);
    // Commits dated long before and long after their parents.
    for (name, time) in [
        ("task/TSK-013-dated-early", START - 9_000_000),
        ("task/TSK-014-dated-late", START + 9_000_000),
    ] {
        f.git(&["switch", "-q", "-c", name, "main"]);
        git_at(
            f.root(),
            time,
            &["commit", "-q", "--allow-empty", "-m", "dated"],
        );
        f.commit(&format!("{name}.txt"), "dated\n");
    }

    f.git(&["switch", "-q", "main"]);
    f.commit("moves.txt", "main moves\n");
    f.git(&["cherry-pick", &squashed[0]]);
    for pick in rebuilt.iter().chain(&part[..1]).chain([&mode]) {
        f.git(&["cherry-pick", pick]);
    }
    f.git(&["mv", "a b", "ab"]);
    f.git(&["commit", "-q", "-m", "rename"]);
    f.git(&["cherry-pick", &spaced[0]]);
    for name in ["task/TSK-004-merged", "task/TSK-013-dated-early"] {
        f.git(&["merge", "-q", "--no-ff", "-m", "land", name]);
    }
    f.git(&["branch", "task/TSK-011-at-tip", "main"]);
    f.git(&["branch", "task/TSK-012-at-base", &base]);

    // A line of its own: one branch landed there, one open.
    f.branch(LINE, &base, &["line.txt"]);
    f.branch("task/TSK-020-on-line", LINE, &["on-line.txt"]);
    f.branch("task/TSK-021-open-on-line", LINE, &["open-on-line.txt"]);
    f.git(&["switch", "-q", LINE]);
    f.git(&[
        "merge",
        "-q",
        "--no-ff",
        "-m",
        "land",
        "task/TSK-020-on-line",
    ]);
    f.git(&["switch", "-q", "main"]);
    f
}

/// Every branch tip with the tip of its target.
fn claims(root: &Path) -> Vec<(String, Oid, Oid)> {
    let repo = Repository::open(root).unwrap();
    let at = |name: &str| repo.revparse_single(name).unwrap().id();
    let (main, line) = (at("main"), at(LINE));
    let branches = repo.branches(Some(git2::BranchType::Local)).unwrap();
    branches
        .map(|branch| branch.unwrap().0)
        .filter_map(|branch| {
            let name = crate::git::name::branch_name(&branch).unwrap();
            let name = name.display().to_string();
            let target = if name.contains("on-line") { line } else { main };
            name.starts_with("task/")
                .then(|| (name, branch.get().target().unwrap(), target))
        })
        .collect()
}

#[test]
fn shared_reads_give_the_one_tip_verdict_on_every_kind_of_branch() {
    let f = every_case();
    let repo = Repository::open(f.root()).unwrap();
    let _judgment = history::judgment();
    let claims = claims(f.root());
    assert_eq!(claims.len(), 16);
    let mut shared = Landings::new(&repo, f.root());
    for target in claims.iter().map(|claim| claim.2).collect::<BTreeSet<_>>() {
        let tips = claims.iter().filter(|claim| claim.2 == target);
        shared.prepare(target, tips.map(|claim| claim.1));
    }
    let mut done = Vec::new();
    for (name, tip, target) in &claims {
        // A tip at its target has nothing to share: the one-tip check answers
        // it from one commit.
        let settled = shared.shared_verdict(*tip, *target).is_some();
        assert_eq!(settled, tip != target, "{name}");
        let verdict = shared.landed(*tip, *target);
        assert_eq!(verdict, landed(&repo, f.root(), *tip, *target), "{name}");
        if verdict {
            done.push(&name["task/TSK-".len()..][..3]);
        }
    }
    done.sort_unstable();
    // 007 is one empty commit. Git finds its like on main: the empty commit
    // that came with 013.
    assert_eq!(
        done,
        ["001", "002", "004", "007", "009", "010", "013", "020"]
    );
}

/// Two targets at one commit, each with its own branches, are both read.
#[test]
fn a_second_target_at_the_same_commit_keeps_its_own_branches() {
    let f = every_case();
    let repo = Repository::open(f.root()).unwrap();
    let _judgment = history::judgment();
    let mut shared = Landings::new(&repo, f.root());
    let claims = claims(f.root());
    let on = |id: &str| {
        let claim = claims.iter().find(|claim| claim.0.contains(id)).unwrap();
        (claim.1, claim.2)
    };
    let (first, second) = (on("TSK-001"), on("TSK-002"));
    shared.prepare(first.1, [first.0]);
    shared.prepare(second.1, [first.0, second.0]);
    assert_eq!(shared.shared_verdict(first.0, first.1), Some(true));
    assert_eq!(shared.shared_verdict(second.0, second.1), Some(true));
}

#[test]
fn the_backlog_and_the_session_start_text_stay_the_same() {
    let f = every_case();
    f.assert_same("every kind of branch");
    assert_eq!(f.state("TSK-001"), State::Landed);
    assert_eq!(f.state("TSK-005"), State::Active);
    assert_eq!(f.state("TSK-020"), State::Landed);

    f.git(&["commit-graph", "write", "--reachable"]);
    f.assert_same("with a commit-graph");

    // The line is rebuilt without the branch that had landed on it.
    f.git(&["branch", "-f", LINE, "task/TSK-012-at-base"]);
    f.assert_same("a line that has moved");
    assert_eq!(f.state("TSK-020"), State::Active);

    // A remote whose copies stand apart from the local branches.
    f.git(&["remote", "add", "origin", "."]);
    for (name, at) in [
        ("main", "main"),
        (LINE, LINE),
        ("task/TSK-001-squashed", "task/TSK-005-open"),
        ("task/TSK-005-open", "task/TSK-005-open"),
    ] {
        f.git(&["update-ref", &format!("refs/remotes/origin/{name}"), at]);
    }
    f.assert_same("a remote copy that differs");
    assert_eq!(f.state("TSK-001"), State::Active);
}

/// The rows of the integration lines ask of every merge whether `main` holds
/// what it brought. One read of `main` answers for all lines.
#[test]
fn the_rows_of_the_lines_read_main_once() {
    const MERGES: usize = 6;
    let f = every_case();
    let merge = |name: &str| {
        f.git(&["merge", "-q", "--no-ff", "-m", "merge", name]);
    };
    for line in ["integration/EPC-001-line", "integration/EPC-001-second"] {
        if line == LINE {
            f.git(&["switch", "-q", line]);
        } else {
            f.git(&["switch", "-q", "-c", line, "task/TSK-012-at-base"]);
        }
        for n in 0..MERGES {
            // Work of the line alone, then what main holds.
            let work = format!("{line}-work-{n}");
            f.branch(&work, line, &[&format!("{work}.txt")]);
            f.git(&["switch", "-q", line]);
            merge(&work);
            f.git(&["branch", "-D", &work]);
            if n % 2 == 0 {
                f.git(&["switch", "-q", "main"]);
                let moved = f.commit(&format!("{line}-main-{n}.txt"), "main\n");
                f.git(&["switch", "-q", line]);
                merge(&moved);
            }
        }
    }
    // Commits dated long before and long after their parents.
    for time in [START - 9_000_000, START + 9_000_000] {
        git_at(
            f.root(),
            time,
            &["commit", "-q", "--allow-empty", "-m", "dated"],
        );
    }
    f.git(&["switch", "-q", "main"]);
    f.commit("ahead.txt", "main is ahead\n");

    let rows = || {
        history::SEARCHES.with(|count| count.set(0));
        history::HISTORY_STEPS.with(|count| count.set(0));
        let rows = super::super::line_drift::read(f.root(), None);
        (format!("{rows:#?}"), history::SEARCHES.with(Cell::get))
    };
    let (before, searches) = as_before(rows);
    assert!(searches >= 2 * MERGES, "{searches}");
    assert!(before.contains("last_sync: Some"), "{before}");
    assert_eq!(rows(), (before, 0));
    let commits = f.git(&["rev-list", "--count", "--branches=integration/*", "main"]);
    let steps = history::HISTORY_STEPS.with(Cell::get);
    assert_eq!(steps.to_string(), commits, "each commit once");

    // Two merge bases: the line took main in while main took the line in.
    let (main_was, line_was) = (
        f.git(&["rev-parse", "main"]),
        f.git(&["rev-parse", "integration/EPC-001-second"]),
    );
    merge(&line_was);
    f.git(&["switch", "-q", "integration/EPC-001-second"]);
    merge(&main_was);
    f.commit("after-the-cross.txt", "line\n");
    f.git(&["switch", "-q", "main"]);
    assert_eq!(rows(), (as_before(rows).0, 0), "two merge bases");

    // A history that cannot be read whole goes to the searches.
    let base = f.git(&["rev-parse", "task/TSK-012-at-base"]);
    let root = f.git(&["rev-list", "--max-parents=0", "main"]);
    f.with_git_file("shallow", &format!("{base}\n"), || {
        assert_eq!(rows().0, as_before(rows).0, "a shallow clone");
    });
    for (object, case) in [(root, "the first commit"), (base, "the base")] {
        f.without_object(&object, || {
            assert_eq!(rows().0, as_before(rows).0, "without {case}");
        });
    }
    f.assert_same("lines with many merges");

    // A line without any commit in common with main.
    let tree = f.git(&["rev-parse", "main^{tree}"]);
    let orphan = f.git(&["commit-tree", &tree, "-m", "orphan"]);
    f.git(&["branch", "integration/EPC-001-unrelated", &orphan]);
    let refused = rows().0;
    assert!(refused.starts_with("Err"), "{refused}");
    assert_eq!(refused, as_before(rows).0, "an unrelated line");
}

#[test]
fn what_cannot_be_read_gives_the_same_answer() {
    let f = every_case();
    let base = f.git(&["rev-parse", "task/TSK-012-at-base"]);
    f.with_git_file("shallow", &format!("{base}\n"), || {
        f.assert_same("a shallow clone");
    });
    let moves = f.git(&["log", "-1", "--format=%H", "--", "moves.txt"]);
    f.with_git_file("shallow", &format!("{moves}\n"), || {
        f.assert_same("a shallow clone cut on main");
    });
    f.with_git_file("info/grafts", &format!("{moves}\n"), || {
        f.assert_same("a graft");
    });
    f.with_git_file("refs/heads/task/TSK-005-gone", &"1".repeat(40), || {
        f.assert_same("a branch at a missing commit");
        assert!(backlog(f.root()).is_err());
    });
    f.with_git_file("refs/heads/task/TSK-005-torn", "not an id\n", || {
        f.assert_same("an unreadable branch");
    });
    let tree = f.git(&["rev-parse", &format!("{moves}^{{tree}}")]);
    let first_part = f.git(&["rev-parse", "task/TSK-003-part~1"]);
    let record = f.git(&["rev-parse", "main:project-management/tasks/TSK-005.md"]);
    for (object, case) in [
        (tree, "a missing tree on main"),
        (moves, "a missing commit on main"),
        (first_part, "a missing commit inside a branch"),
        (record, "a missing record"),
    ] {
        f.without_object(&object, || f.assert_same(case));
    }
    f.assert_same("everything back in place");
}

/// `main` takes in a branch and an old side line with one merge of three
/// parents. The search for the branch ends at once, and must still not call
/// it landed when the third side cannot be read to its end.
#[test]
fn a_side_that_cannot_be_read_beside_a_landed_branch_proves_nothing() {
    let f = Fixture::new();
    f.task("TSK-001", "main", "[]");
    f.commit("base.txt", "base\n");
    let side = f.branch("side", "main", &["s1.txt", "s2.txt", "s3.txt"]);
    let work = f.branch("task/TSK-001-work", "main", &["work.txt"]);
    f.git(&["switch", "-q", "main"]);
    let first = f.commit("main.txt", "main\n");
    let tree = f.git(&["rev-parse", "main^{tree}"]);
    let parents = ["-p", &first, "-p", &work[0], "-p", &side[2]];
    let merge = [&["commit-tree", &tree, "-m", "land"][..], &parents[..]].concat();
    let merge = f.git(&merge);
    f.git(&["reset", "-q", "--hard", &merge]);
    f.git(&["branch", "-D", "side"]);

    let verdicts = |case: &str| {
        let repo = Repository::open(f.root()).unwrap();
        let _judgment = history::judgment();
        let (tip, target) = (
            Oid::from_str(&work[0]).unwrap(),
            Oid::from_str(&merge).unwrap(),
        );
        let mut shared = Landings::new(&repo, f.root());
        shared.prepare(target, [tip]);
        let verdict = shared.landed(tip, target);
        assert_eq!(verdict, landed(&repo, f.root(), tip, target), "{case}");
        verdict
    };
    assert!(verdicts("the whole history"));
    f.assert_same("the whole history");
    assert_eq!(f.state("TSK-001"), State::Landed);

    for cut in [&side[2], &side[0]] {
        f.with_git_file("shallow", &format!("{cut}\n"), || {
            assert!(!verdicts("a shallow side"));
            f.assert_same("a shallow side");
            assert_eq!(f.state("TSK-001"), State::Active);
        });
        f.without_object(cut, || {
            assert!(!verdicts("a side without a commit"));
            f.assert_same("a side without a commit");
            assert_eq!(f.state("TSK-001"), State::Active);
        });
    }
}

/// A record parsed before does not stand in for one that the repository read
/// now cannot give.
#[test]
fn a_parsed_record_is_given_only_while_its_blob_reads() {
    let f = every_case();
    let records = |root: &Path| {
        let repo = Repository::open(root).unwrap();
        let tree = repo.revparse_single("main^{tree}").unwrap();
        records_from_tree(&repo, tree.as_tree().unwrap())
            .map(|records| records.len())
            .map_err(|error| error.to_string())
    };
    let blob = |id: &str| f.git(&["rev-parse", &format!("main:project-management/{id}.md")]);
    let (record, other) = (blob("tasks/TSK-005"), blob("tasks/TSK-006"));
    let object = |id: &str| f.root().join(".git/objects").join(&id[..2]).join(&id[2..]);

    let _judgment = history::judgment();
    let all = records(f.root()).unwrap();
    RECORD_PARSES.with(|count| count.set(0));
    assert_eq!(records(f.root()), Ok(all));
    assert_eq!(RECORD_PARSES.with(Cell::get), 0, "parsed once");
    f.without_object(&record, || {
        let error = records(f.root()).unwrap_err();
        assert!(error.contains("TSK-005"), "{error}");
        // An object file is there, but holds another content.
        fs::write(object(&record), fs::read(object(&other)).unwrap()).unwrap();
        let error = records(f.root()).unwrap_err();
        assert!(error.contains("TSK-005"), "{error}");
        fs::remove_file(object(&record)).unwrap();
    });
    assert_eq!(records(f.root()), Ok(all));

    // Another repository with the same tree, but without this record.
    let second = tempfile::tempdir().unwrap();
    let copy = Repository::init_bare(second.path()).unwrap();
    for folder in fs::read_dir(f.root().join(".git/objects")).unwrap() {
        let folder = folder.unwrap();
        let to = copy.path().join("objects").join(folder.file_name());
        fs::create_dir_all(&to).unwrap();
        for file in fs::read_dir(folder.path()).unwrap() {
            let file = file.unwrap();
            if file.path() != object(&record) {
                fs::copy(file.path(), to.join(file.file_name())).unwrap();
            }
        }
    }
    let main = Oid::from_str(&f.git(&["rev-parse", "main"])).unwrap();
    copy.reference("refs/heads/main", main, true, "copy")
        .unwrap();
    let error = records(second.path()).unwrap_err();
    assert!(error.contains("TSK-005"), "{error}");
}

/// The record blobs that `read` opened, in order.
fn opened(read: impl FnOnce()) -> Vec<Oid> {
    OPENED_BLOBS.with(|opened| opened.borrow_mut().clear());
    read();
    OPENED_BLOBS.with(|opened| opened.borrow().clone())
}

/// A second line with its own version of one record: every other record is
/// the same blob as on `main` and on the first line.
fn with_a_second_line() -> (Fixture, String) {
    let f = every_case();
    f.git(&["switch", "-q", "-c", "integration/EPC-001-second", LINE]);
    f.task("TSK-006", LINE, "[]");
    f.commit("second.txt", "second\n");
    let own = f.git(&["rev-parse", "HEAD:project-management/tasks/TSK-006.md"]);
    f.git(&["switch", "-q", "main"]);
    (f, own)
}

#[test]
fn a_record_blob_on_several_lines_is_opened_once() {
    let (f, own) = with_a_second_line();
    f.assert_same("a line with its own version of a record");
    let orient = || drop(crate::hooks::orient::generate(f.root()));
    let distinct = |blobs: &[Oid]| blobs.iter().copied().collect::<BTreeSet<_>>();

    let now = opened(orient);
    let blobs = distinct(&now);
    assert_eq!(now.len(), blobs.len(), "each blob once");
    assert!(blobs.contains(&Oid::from_str(&own).unwrap()));

    let before = opened(|| as_before(orient));
    assert_eq!(distinct(&before), blobs, "the same blobs");
    assert!(before.len() > 2 * now.len(), "{}", before.len());
}

/// The first read of a blob is the check: a missing or damaged one is
/// named, whether `main` or one line alone holds it. On a tip the backlog
/// lists, the record is left out and named with its reason, and the rest is
/// listed (TSK-1838).
#[test]
fn a_record_blob_that_cannot_be_read_is_named_as_before() {
    let (f, own) = with_a_second_line();
    let object = |id: &str| f.root().join(".git/objects").join(&id[..2]).join(&id[2..]);
    let blob = |id: &str| {
        f.git(&[
            "rev-parse",
            &format!("main:project-management/tasks/{id}.md"),
        ])
    };
    let (shared, other) = (blob("TSK-005"), blob("TSK-007"));
    let text = || crate::hooks::orient::generate(f.root()).into_string();
    let lost = "cannot read record size";
    let damaged = "cannot read blob";

    let on_main = |why: &str| {
        f.assert_same(why);
        let backlog = backlog(f.root()).unwrap();
        // Every tip that holds the shared blob names it; `main` among them.
        assert!(
            backlog.skipped.iter().any(|record| {
                record.path == "project-management/tasks/TSK-005.md"
                    && record.reason.contains(why)
                    && record.at == "main"
            }),
            "{:?}",
            backlog.skipped
        );
        assert!(!backlog
            .entries
            .iter()
            .any(|entry| entry.task_id == "TSK-005"));
    };
    f.without_object(&shared, || {
        on_main(lost);
        // An object file is there, but holds another content.
        fs::write(object(&shared), fs::read(object(&other)).unwrap()).unwrap();
        on_main(damaged);
        fs::remove_file(object(&shared)).unwrap();
    });

    let on_the_line = |why: &str| {
        f.assert_same(why);
        assert!(backlog(f.root()).is_ok(), "the backlog does not read it");
        let text = text();
        let rows = text.split("integration lines unavailable: ").nth(1);
        let named = format!("project-management/tasks/TSK-006.md: {why}");
        assert!(rows.is_some_and(|rows| rows.contains(&named)), "{text}");
    };
    f.without_object(&own, || {
        on_the_line(lost);
        fs::write(object(&own), fs::read(object(&other)).unwrap()).unwrap();
        on_the_line(damaged);
        fs::remove_file(object(&own)).unwrap();
    });
    f.assert_same("everything back in place");
}

/// What a follow-up command saves is read for itself: `target_tasks`, alone
/// or for an observed link, opens every record blob as often as without the
/// shared reads, also after a shown backlog and inside a view still open.
#[test]
fn what_a_follow_up_saves_is_read_for_itself() {
    use crate::coord::{due, reference, transition};
    let (f, _) = with_a_second_line();
    let root = f.root();
    f.git(&["remote", "add", "origin", &root.display().to_string()]);
    f.git(&["fetch", "-q", "origin"]);
    let tasks = || target_tasks(root).unwrap();
    let alone = opened(|| assert!(as_before(tasks)["TSK-005"].claimed));
    let distinct: BTreeSet<_> = alone.iter().collect();
    assert!(alone.len() > 2 * distinct.len(), "{}", alone.len());

    // As `follow add` and `follow check` observe the link they save.
    let link = reference::Link {
        kind: reference::LinkKind::Prerequisite,
        target: reference::Target::Record {
            id: "TSK-005".into(),
            uid: None,
            repository: String::new(),
        },
    };
    let ledger = transition::Ledger::default();
    let observe = || {
        let mut observer = due::RepoObserver::new(root, false);
        due::observe(&link, &ledger, &[], &mut observer).state
    };
    let each_reads = |when: &str| {
        assert_eq!(opened(|| drop(tasks())), alone, "{when}");
        let observed = opened(|| assert_eq!(observe(), "claimed", "{when}"));
        assert_eq!(observed, alone, "observed {when}");
    };
    each_reads("alone");
    assert!(backlog_to_show(root).is_ok());
    each_reads("after a shown backlog");

    let _view = records_once();
    assert!(backlog_to_show(root).is_ok());
    let kept = kept_records();
    assert!(kept > 0);
    each_reads("inside an open view");
    let record = f.git(&["rev-parse", "main:project-management/tasks/TSK-005.md"]);
    f.without_object(&record, || {
        let shown = backlog_to_show(root).unwrap();
        assert!(shown.skipped.is_empty(), "the view has the record");
        assert!(target_tasks(root).is_err());
        assert_eq!(observe(), "unknown");
    });
    assert_eq!(kept_records(), kept, "the view goes on");
}

/// A shown backlog inside a longer judgment, as in `codeflow status`, neither
/// trusts what was read before it nor passes on what it read itself.
#[test]
fn the_records_of_one_backlog_stay_inside_it() {
    let f = every_case();
    let record = f.git(&["rev-parse", "main:project-management/tasks/TSK-005.md"]);
    let repo = Repository::open(f.root()).unwrap();
    let tree = repo.revparse_single("main^{tree}").unwrap();
    let read = || records_from_tree(&repo, tree.as_tree().unwrap()).is_ok();

    let _judgment = history::judgment();
    assert!(read());
    f.without_object(&record, || {
        // Read again at start: the missing blob is found and the record is
        // left out and named, never taken from an earlier read (TSK-1838).
        let shown = backlog_to_show(f.root()).unwrap();
        assert!(
            shown
                .skipped
                .iter()
                .any(|left| left.path == "project-management/tasks/TSK-005.md"),
            "read again at start: {:?}",
            shown.skipped
        );
    });
    assert_eq!(kept_records(), 0, "after an error");
    assert!(backlog_to_show(f.root()).is_ok());
    assert_eq!(kept_records(), 0, "after an answer");
    f.without_object(&record, || {
        assert!(!read(), "read again after its end");
    });
}

/// A session start that ends in a panic keeps nothing either, though the
/// judgment around it goes on.
#[test]
fn a_view_left_by_a_panic_keeps_no_records() {
    let f = every_case();
    let _judgment = history::judgment();
    let seen = std::rc::Rc::new(Cell::new(0));
    let kept = std::rc::Rc::clone(&seen);
    crate::hooks::orient::BEFORE_LINES.with(|step| {
        *step.borrow_mut() = Some(Box::new(move || {
            kept.set(kept_records());
            panic!("in the middle of the view");
        }));
    });
    let view = std::panic::AssertUnwindSafe(|| crate::hooks::orient::generate(f.root()));
    assert!(std::panic::catch_unwind(view).is_err());
    assert!(seen.get() > 0, "the view had records when it ended");
    assert_eq!(kept_records(), 0);

    // The next view opens and parses every record again.
    let (work, _) = count(f.root());
    assert_eq!((work.opened, work.records), (seen.get(), seen.get()));
}

/// Orient reads the history facts again for the line rows, so an overlay or
/// a shallow cut that appears after the tasks line is seen there.
#[test]
fn the_line_rows_see_history_metadata_that_changed_after_the_tasks_line() {
    let f = every_case();
    let base = f.git(&["rev-parse", "task/TSK-012-at-base"]);
    for (path, refusal) in [
        ("info/grafts", "overlays its recorded history"),
        ("shallow", "this clone is shallow"),
    ] {
        let file = f.root().join(".git").join(path);
        let (put, text) = (file.clone(), format!("{base}\n"));
        crate::hooks::orient::BEFORE_LINES.with(|step| {
            *step.borrow_mut() = Some(Box::new(move || {
                fs::create_dir_all(put.parent().unwrap()).unwrap();
                fs::write(&put, text).unwrap();
            }));
        });
        let text = crate::hooks::orient::generate(f.root()).into_string();
        fs::remove_file(&file).unwrap();
        assert!(text.contains("Merged, not closed 7"), "{path}: {text}");
        let rows = text.split("integration lines unavailable: ").nth(1);
        assert!(
            rows.is_some_and(|rows| rows.contains(refusal)),
            "{path}: {text}"
        );
    }
}

#[test]
fn an_answer_that_does_not_name_every_commit_is_refused() {
    let (one, two) = (
        Oid::from_str(&"1".repeat(40)).unwrap(),
        Oid::from_str(&"2".repeat(40)).unwrap(),
    );
    let asked = BTreeSet::from([one, two]);
    // A path that spells a commit id stays a path.
    let whole = format!("{one}\0:100644 100644 a b M\0{two}\0{two}\0");
    let read = parse_raw(whole.as_bytes(), &asked).unwrap();
    assert!(read[&one].is_some() && read[&two].is_none());
    for torn in [
        String::new(),
        format!("{one}\0"),
        format!("{two}\0{one}\0"),
        format!("{one}\0{two}"),
        format!("{one}\0{two}\0:100644 100644 a b M\0"),
        format!("{one}\0{two}\0left over\0"),
    ] {
        assert!(parse_raw(torn.as_bytes(), &asked).is_err(), "{torn:?}");
    }
}

/// What one session start reads.
#[derive(Debug, Clone, Copy)]
struct Work {
    commits: usize,
    processes: usize,
    records: usize,
    opened: usize,
}

fn count(root: &Path) -> (Work, String) {
    OPENED_BLOBS.with(|opened| opened.borrow_mut().clear());
    history::HISTORY_STEPS.with(|count| count.set(0));
    SPAWNS.with(|count| count.set(0));
    RECORD_PARSES.with(|count| count.set(0));
    let text = crate::hooks::orient::generate(root).into_string();
    let work = Work {
        commits: history::HISTORY_STEPS.with(Cell::get),
        processes: SPAWNS.with(Cell::get),
        records: RECORD_PARSES.with(Cell::get),
        opened: OPENED_BLOBS.with(|opened| opened.borrow().len()),
    };
    (work, text)
}

/// The work of a session start grows with what the repository holds, never
/// with branches times history. Before, every branch walked `main` again and
/// every line and dependency parsed every record again.
#[test]
fn a_session_start_reads_each_commit_and_record_once() {
    const BRANCHES: usize = 150;
    const HISTORY: usize = 100;
    const SQUASHED: usize = 3;
    const LINES: usize = 4;
    const WORKTREES: usize = 12;
    let f = Fixture::new();
    for n in 1..=BRANCHES {
        // Some tasks wait on work that lands on a line.
        let deps = if n % 10 == 0 { "[TSK-901]" } else { "[]" };
        f.task(&format!("TSK-{n:03}"), "main", deps);
    }
    f.task("TSK-901", "integration/EPC-001-0", "[]");
    f.commit("base.txt", "base\n");

    let repo = Repository::open(f.root()).unwrap();
    let time = Cell::new(f.time.get());
    let child = |parent: Oid, path: &str, text: &str| {
        time.set(time.get() + 60);
        let who = git2::Signature::new("Test", "test@example.com", &git2::Time::new(time.get(), 0))
            .unwrap();
        let parent = repo.find_commit(parent).unwrap();
        let blob = repo.blob(text.as_bytes()).unwrap();
        let tree = git2::build::TreeUpdateBuilder::new()
            .upsert(path, blob, git2::FileMode::Blob)
            .unwrap()
            .create_updated(&repo, &parent.tree().unwrap())
            .unwrap();
        let tree = repo.find_tree(tree).unwrap();
        repo.commit(None, &who, &who, path, &tree, &[&parent])
            .unwrap()
    };
    let set = |name: &str, oid: Oid| {
        repo.reference(&format!("refs/heads/{name}"), oid, true, "fixture")
            .unwrap();
    };
    let base = repo.head().unwrap().target().unwrap();
    let mut main = vec![base];
    for n in 0..HISTORY {
        main.push(child(main[n], &format!("src/main-{n}.txt"), "main\n"));
    }
    for n in 1..=BRANCHES {
        let path = format!("src/work-{n}.txt");
        set(
            &format!("task/TSK-{n:03}-work"),
            child(main[n % HISTORY], &path, "work\n"),
        );
        if n <= SQUASHED {
            main.push(child(main[main.len() - 1], &path, "work\n"));
        }
    }
    set("main", main[main.len() - 1]);
    for (n, from) in main.iter().take(LINES).enumerate() {
        set(
            &format!("integration/EPC-001-{n}"),
            child(*from, &format!("src/line-{n}.txt"), "line\n"),
        );
    }
    f.git(&["reset", "-q", "--hard", "main"]);
    let trees: Vec<PathBuf> = (0..WORKTREES)
        .map(|n| f.root().join(".worktrees").join(format!("tree-{n}")))
        .collect();
    fs::create_dir_all(f.root().join(".worktrees")).unwrap();
    for (n, tree) in trees.iter().enumerate() {
        repo.worktree(&format!("tree-{n}"), tree, None).unwrap();
    }

    let (before, text_before) = as_before(|| count(f.root()));
    let (now, text) = count(f.root());
    assert_eq!(text, text_before);
    assert!(text.contains("In progress 147"), "{text}");

    // Every commit once for the verdicts, and once more for the line rows,
    // which hold no task branches.
    let verdicts = main.len() + BRANCHES + LINES;
    let enough = verdicts + main.len() + LINES;
    assert!(now.commits <= enough, "{now:?}, {enough} are enough");
    // One process names all changed paths; Git proves each landed branch.
    assert_eq!(now.processes, 1 + SQUASHED, "{now:?}");
    // Every task and the epic once, whatever number of lines holds them.
    assert_eq!(now.records, BRANCHES + 2, "{now:?}");
    assert_eq!(now.opened, BRANCHES + 2, "{now:?}");

    // The same bounds refuse the reads as they were.
    assert!(before.opened > 5 * now.opened, "{before:?}");
    assert!(before.commits > 5 * enough, "{before:?}");
    assert!(before.records > 5 * now.records, "{before:?}");
}
