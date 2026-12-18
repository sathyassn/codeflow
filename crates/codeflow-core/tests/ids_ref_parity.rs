//! TSK-1517: the id-registry judgments read the code refs' records with a
//! fixed number of Git children, and refuse where and as they did with one
//! child for each tip. Every test uses the public calls alone, so the same
//! file compiles and runs on a revision from before the change: there the
//! refusal, order and object-store tests pass and the child count fails.

use std::path::{Path, PathBuf};

use codeflow_core::ids::check::{self, Report};
use codeflow_core::ids::{Git, IdsError};
use git2::{Oid, Repository};

const TASK: &str = "project-management/tasks/TSK-001.md";
const TEXT: &[u8] = b"---\nid: TSK-001\nuid: 00000000-0000-4000-8000-000000000001\n---\n";
const OTHER: &[u8] = b"---\nid: TSK-001\nuid: 00000000-0000-4000-8000-000000000002\n---\n";
const GONE: &[u8] = b"---\nid: TSK-001\nuid: 00000000-0000-4000-8000-000000000003\n---\n";
const BAD: &[u8] = b"---\nid: TSK-001\nuid: caf\xff\n---\n";
const LEGACY: &[u8] = b"---\nid: TSK-001\n---\nrecord without a uid\n";

/// A scratch repository: `main` and an empty registry at `base`, and `head`,
/// a commit with no ref that adds TSK-001.
struct World {
    dir: tempfile::TempDir,
    repo: Repository,
    base: Oid,
    head: Oid,
}

impl World {
    fn new() -> World {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(dir.path()).unwrap();
        let mut config = repo.config().unwrap();
        config.set_str("user.name", "fixture").unwrap();
        config.set_str("user.email", "t@example.test").unwrap();
        let base = commit(&repo, None, "base", &[]);
        let head = commit(&repo, Some(TEXT), "head", &[base]);
        let world = World {
            dir,
            repo,
            base,
            head,
        };
        world.branch("main", base);
        world.branch("codeflow/registry", base);
        world.repo.set_head("refs/heads/main").unwrap();
        world
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    fn branch(&self, name: &str, tip: Oid) {
        self.repo
            .reference(&format!("refs/heads/{name}"), tip, true, "fixture")
            .unwrap();
    }

    /// Branch `topic-<n>`, one commit past the base that holds `record`.
    fn topic(&self, n: usize, record: &[u8]) -> Oid {
        let tip = commit(&self.repo, Some(record), &n.to_string(), &[self.base]);
        self.branch(&format!("topic-{n:03}"), tip);
        tip
    }

    /// The path of a loose object.
    fn object(&self, id: Oid) -> PathBuf {
        let id = id.to_string();
        self.repo
            .path()
            .join("objects")
            .join(&id[..2])
            .join(&id[2..])
    }

    fn remove(&self, id: Oid) {
        std::fs::remove_file(self.object(id)).unwrap();
    }

    fn blob(&self, text: &[u8]) -> Oid {
        self.repo.blob(text).unwrap()
    }

    fn tree(&self, commit: Oid) -> Oid {
        self.repo.find_commit(commit).unwrap().tree_id()
    }

    fn check(&self) -> String {
        outcome(check::check(&Git::new(self.root()), None))
    }

    fn merge_rule(&self) -> String {
        merge_rule(self.root(), self.base, self.head)
    }

    fn both(&self) -> [String; 2] {
        [self.check(), self.merge_rule()]
    }

    /// Move `objects` of this repository to an alternate store named by
    /// `quote` in `info/alternates`, and return the store.
    #[cfg(unix)]
    fn move_to_alternate(&self, objects: &[Oid], quote: bool) -> tempfile::TempDir {
        let store = tempfile::tempdir().unwrap();
        // The name needs its quotes: git reads an unquoted line as it stands.
        let alternate = store.path().join(if quote { "al\"t" } else { "alt" });
        for id in objects {
            let from = self.object(*id);
            let to = alternate.join(from.strip_prefix(self.repo.path().join("objects")).unwrap());
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::rename(from, to).unwrap();
        }
        self.name_alternate(&alternate, quote);
        store
    }

    /// Move every object to an alternate store with a C-quoted name.
    #[cfg(unix)]
    fn move_all_to_quoted_alternate(&self) -> tempfile::TempDir {
        let store = tempfile::tempdir().unwrap();
        let alternate = store.path().join("al\"t");
        let objects = self.repo.path().join("objects");
        std::fs::rename(&objects, &alternate).unwrap();
        self.name_alternate(&alternate, true);
        store
    }

    #[cfg(unix)]
    fn name_alternate(&self, alternate: &Path, quote: bool) {
        let name = alternate.to_str().unwrap();
        let line = if quote {
            format!("\"{}\"\n", name.replace('"', "\\\""))
        } else {
            format!("{name}\n")
        };
        let info = self.repo.path().join("objects/info");
        std::fs::create_dir_all(&info).unwrap();
        std::fs::write(info.join("alternates"), line).unwrap();
    }
}

/// A commit whose tree holds `readme`, and TSK-001 when `record` is given.
fn commit(repo: &Repository, record: Option<&[u8]>, readme: &str, parents: &[Oid]) -> Oid {
    let record = record.map(|text| ("TSK-001.md", repo.blob(text).unwrap(), 0o100_644));
    commit_entries(repo, record.as_slice(), readme, parents)
}

/// A commit whose tree holds `readme`, and the task records `entries`, each a
/// file name, an object and its mode.
fn commit_entries(
    repo: &Repository,
    entries: &[(&str, Oid, i32)],
    readme: &str,
    parents: &[Oid],
) -> Oid {
    let mut root = repo.treebuilder(None).unwrap();
    let blob = repo.blob(readme.as_bytes()).unwrap();
    root.insert("README.md", blob, 0o100_644).unwrap();
    if !entries.is_empty() {
        let mut tasks = repo.treebuilder(None).unwrap();
        for (name, id, mode) in entries {
            tasks.insert(name, *id, *mode).unwrap();
        }
        let mut management = repo.treebuilder(None).unwrap();
        let tree = tasks.write().unwrap();
        management.insert("tasks", tree, 0o040_000).unwrap();
        let tree = management.write().unwrap();
        root.insert("project-management", tree, 0o040_000).unwrap();
    }
    let tree = repo.find_tree(root.write().unwrap()).unwrap();
    let time = git2::Time::new(1_700_000_000, 0);
    let who = git2::Signature::new("fixture", "t@example.test", &time).unwrap();
    let parents: Vec<_> = parents
        .iter()
        .map(|id| repo.find_commit(*id).unwrap())
        .collect();
    let parents: Vec<_> = parents.iter().collect();
    repo.commit(None, &who, &who, readme, &tree, &parents)
        .unwrap()
}

/// What a judgment reports, line by line, or the text it refuses with.
fn outcome(result: Result<Report, IdsError>) -> String {
    match result {
        Ok(report) => format!("{report:?}"),
        Err(error) => error.to_string(),
    }
}

fn merge_rule(root: &Path, base: Oid, head: Oid) -> String {
    outcome(check::merge_rule(
        &Git::new(root),
        &base.to_string(),
        &head.to_string(),
    ))
}

fn missing(blob: Oid) -> String {
    format!(
        "git cat-file: requested blob {blob} is missing; repair the repository objects, then retry"
    )
}

/// The refusal of [`BAD`] under the name that the judgment gives it.
fn not_text(record: &str) -> String {
    let error = String::from_utf8(BAD.to_vec()).unwrap_err();
    format!("record {record} is not valid UTF-8: {error}")
}

/// The refusal of the `ls-tree` that lists a tip's records, with Git's own
/// words for it.
fn listing_refusal(root: &Path, tip: Oid) -> String {
    let tip = tip.to_string();
    let args = [
        "ls-tree",
        "-r",
        "-z",
        "--full-tree",
        &tip,
        "--",
        "project-management",
        "docs/decisions",
    ];
    let out = codeflow_core::git::command()
        .args(args)
        .current_dir(root)
        .env("LC_ALL", "C")
        .output()
        .unwrap();
    assert!(!out.status.success(), "the fixture's listing must refuse");
    let words = String::from_utf8(out.stderr).unwrap();
    format!("git {}: {}", args.join(" "), words.trim())
}

// ---- The first refusal ----------------------------------------------------

#[test]
fn an_earlier_undecodable_record_refuses_before_a_later_missing_blob() {
    let world = World::new();
    world.topic(0, BAD);
    world.topic(1, GONE);
    world.remove(world.blob(GONE));
    assert_eq!(world.both(), [not_text(TASK), not_text(TASK)]);
}

#[test]
fn an_earlier_missing_blob_refuses_before_a_later_undecodable_record() {
    let world = World::new();
    world.topic(0, GONE);
    world.topic(1, BAD);
    let gone = world.blob(GONE);
    world.remove(gone);
    assert_eq!(world.both(), [missing(gone), missing(gone)]);
}

#[test]
fn an_earlier_missing_blob_refuses_before_a_later_missing_tree() {
    let world = World::new();
    world.topic(0, GONE);
    let tip = world.topic(1, OTHER);
    let gone = world.blob(GONE);
    world.remove(gone);
    world.remove(world.tree(tip));
    assert_eq!(world.both(), [missing(gone), missing(gone)]);
}

#[test]
fn a_missing_tip_tree_refuses_with_the_listing_refusal() {
    let world = World::new();
    world.topic(0, OTHER);
    let tip = world.topic(1, TEXT);
    world.remove(world.tree(tip));
    let refusal = listing_refusal(world.root(), tip);
    assert_eq!(world.both(), [refusal.clone(), refusal]);
}

#[test]
fn a_missing_record_subtree_refuses_with_the_listing_refusal() {
    let world = World::new();
    world.topic(0, OTHER);
    let tip = world.topic(1, GONE);
    let tree = world.repo.find_tree(world.tree(tip)).unwrap();
    world.remove(tree.get_name("project-management").unwrap().id());
    let refusal = listing_refusal(world.root(), tip);
    assert_eq!(world.both(), [refusal.clone(), refusal]);
}

#[test]
fn a_missing_tip_blob_refuses_with_its_id() {
    let world = World::new();
    world.topic(0, OTHER);
    world.topic(1, GONE);
    let gone = world.blob(GONE);
    world.remove(gone);
    assert_eq!(world.both(), [missing(gone), missing(gone)]);
}

/// The words are those of a batch read of the tip's blobs.
#[test]
fn a_damaged_tip_blob_refuses_as_the_batch_does() {
    let world = World::new();
    world.topic(0, OTHER);
    world.topic(1, GONE);
    let gone = world.blob(GONE);
    world.remove(gone);
    std::fs::write(world.object(gone), b"not a loose object").unwrap();
    let batch = Git::new(world.root()).blobs(&[gone.to_string()]);
    let expected = batch.unwrap_err().to_string();
    assert_eq!(world.both(), [expected.clone(), expected]);
}

#[test]
fn a_tip_is_judged_before_the_next_tip_is_read() {
    let world = World::new();
    let lost = commit(&world.repo, None, "lost", &[world.base]);
    let first = commit(&world.repo, Some(LEGACY), "first", &[lost]);
    world.branch("topic-000", first);
    world.topic(1, GONE);
    world.remove(lost);
    let gone = world.blob(GONE);
    world.remove(gone);
    // Judging the first tip's copy reads its history, which refuses.
    let refused = world.merge_rule();
    assert!(refused.starts_with("git log --reverse"), "{refused}");
    // The plain check reads every tip before it judges one.
    assert_eq!(world.check(), missing(gone));
}

#[test]
fn a_missing_range_blob_refuses_with_its_revision_and_path() {
    let world = World::new();
    world.topic(0, OTHER);
    world.remove(world.blob(TEXT));
    let spec = format!("{}:{TASK}", world.head);
    let expected = format!(
        "git cat-file: requested blob {spec} is missing; repair the repository objects, then retry"
    );
    assert_eq!(world.merge_rule(), expected);
}

#[test]
fn an_undecodable_range_record_refuses_with_its_revision_and_path() {
    let mut world = World::new();
    world.topic(0, OTHER);
    world.head = commit(&world.repo, Some(BAD), "bad", &[world.base]);
    let record = format!("{}:{TASK}", world.head);
    assert_eq!(world.merge_rule(), not_text(&record));
}

// ---- A shared read that fails and is read again ---------------------------

#[cfg(unix)]
const GITLINK: i32 = 0o160_000;

#[cfg(unix)]
fn wrong_kind(commit: Oid) -> String {
    format!(
        "git cat-file: requested blob {commit} is a commit; repair the repository objects, then retry"
    )
}

#[cfg(unix)]
#[test]
fn a_tip_read_again_refuses_a_record_that_is_not_a_blob() {
    let world = World::new();
    let linked = commit(&world.repo, None, "linked", &[]);
    let entries = [("TSK-001.md", linked, GITLINK)];
    let tip = commit_entries(&world.repo, &entries, "tip", &[world.base]);
    world.branch("topic-000", tip);
    // Only the shared child is asked for the tip's tree by this name.
    for plain in [true, false] {
        let text = ended_at(&world, &format!("{tip}^{{tree}}"), plain);
        assert!(text.contains(&wrong_kind(linked)), "{text}");
    }
}

#[cfg(unix)]
#[test]
fn a_range_read_again_refuses_a_record_that_is_not_a_blob() {
    let mut world = World::new();
    let linked = commit(&world.repo, None, "linked", &[]);
    let entries = [("TSK-001.md", linked, GITLINK)];
    world.head = commit_entries(&world.repo, &entries, "head", &[world.base]);
    // Only the shared child is asked for the range's record by its id.
    let text = ended_at(&world, &linked.to_string(), false);
    assert!(text.contains(&wrong_kind(linked)), "{text}");
}

/// The refusal of the read that is made again wins over the kind.
#[cfg(unix)]
#[test]
fn a_tip_read_again_keeps_the_refusal_of_that_read() {
    let world = World::new();
    let linked = commit(&world.repo, None, "linked", &[]);
    let gone = world.blob(GONE);
    let entries = [
        ("TSK-001.md", linked, GITLINK),
        ("TSK-002.md", gone, 0o100_644),
    ];
    let tip = commit_entries(&world.repo, &entries, "tip", &[world.base]);
    world.branch("topic-000", tip);
    world.remove(gone);
    for plain in [true, false] {
        let text = ended_at(&world, &format!("{tip}^{{tree}}"), plain);
        assert!(text.contains(&missing(gone)), "{text}");
    }
}

#[cfg(unix)]
#[test]
fn a_range_read_again_keeps_the_refusal_of_that_read() {
    let mut world = World::new();
    let linked = commit(&world.repo, None, "linked", &[]);
    let entries = [
        ("TSK-001.md", linked, GITLINK),
        ("TSK-002.md", world.blob(BAD), 0o100_644),
    ];
    world.head = commit_entries(&world.repo, &entries, "head", &[world.base]);
    let record = format!("{}:project-management/tasks/TSK-002.md", world.head);
    let text = ended_at(&world, &linked.to_string(), false);
    assert!(text.contains(&not_text(&record)), "{text}");
    assert_eq!(world.merge_rule(), not_text(&record));
}

// ---- The object store -----------------------------------------------------

#[cfg(unix)]
fn alternate_holds_a_required_tree(quote: bool) {
    let world = World::new();
    let tip = world.topic(0, OTHER);
    let tree = world.tree(tip);
    let records = world.repo.find_tree(tree).unwrap();
    let records = records.get_name("project-management").unwrap().id();
    let before = world.both();
    assert!(before[1].contains("uniqueness: TSK-001"), "{}", before[1]);
    let _store = world.move_to_alternate(&[tree, records], quote);
    assert_eq!(world.both(), before);
}

#[cfg(unix)]
#[test]
fn an_alternate_store_holds_a_required_tree() {
    alternate_holds_a_required_tree(false);
}

#[cfg(unix)]
#[test]
fn an_alternate_store_with_a_quoted_path_holds_a_required_tree() {
    alternate_holds_a_required_tree(true);
}

/// Provenance, which lists trees for the plain check, seed and backfill, with
/// every object in an alternate store with a C-quoted path.
#[cfg(unix)]
#[test]
fn seed_check_and_backfill_read_a_quoted_alternate_store() {
    use codeflow_core::ids::{seed, Ledger, RegId, REGISTRY_REF};
    let mut world = World::new();
    let added = commit(&world.repo, Some(OTHER), "added", &[world.base]);
    let removed = commit(&world.repo, None, "removed", &[added]);
    world.head = commit(&world.repo, Some(LEGACY), "added again", &[removed]);
    world.branch("main", world.head);
    let task = world.root().join(TASK);
    std::fs::create_dir_all(task.parent().unwrap()).unwrap();
    std::fs::write(&task, LEGACY).unwrap();
    let _store = world.move_all_to_quoted_alternate();

    let id = RegId::parse("TSK-001").unwrap();
    let seeded = seed::seed(world.root(), None).unwrap();
    assert_eq!(seeded.registered, std::slice::from_ref(&id));
    let ledger = Ledger::read(&Git::new(world.root()), REGISTRY_REF).unwrap();
    let introduced = ledger.entry(&id).unwrap().introduced.clone();
    assert_eq!(introduced, format!("{}@main", world.head));
    let report = check::check(&Git::new(world.root()), None).unwrap();
    let named = report.warns.iter().any(|line| line.contains("TSK-001"));
    assert!(report.passed() && !named, "{report:?}");
    let report = check::merge_rule(
        &Git::new(world.root()),
        &world.base.to_string(),
        &world.head.to_string(),
    )
    .unwrap();
    assert!(report.passed(), "{report:?}");
    assert!(
        report
            .info
            .iter()
            .any(|line| line == "bound by provenance: TSK-001 (no uid before backfill)"),
        "{report:?}"
    );
    let backfilled = seed::backfill(world.root()).unwrap();
    assert_eq!(backfilled.written, [id]);
}

#[test]
fn a_linked_worktree_gives_the_same_reports() {
    let world = World::new();
    world.topic(0, OTHER);
    let place = tempfile::tempdir().unwrap();
    let linked = place.path().join("linked");
    world.repo.worktree("linked", &linked, None).unwrap();
    let before = world.both();
    assert!(before[1].contains("uniqueness: TSK-001"), "{}", before[1]);
    assert_eq!(outcome(check::check(&Git::new(&linked), None)), before[0]);
    assert_eq!(merge_rule(&linked, world.base, world.head), before[1]);
}

#[test]
fn a_call_from_a_subfolder_gives_the_same_report() {
    let world = World::new();
    world.topic(0, OTHER);
    let folder = world.root().join("src/deep");
    std::fs::create_dir_all(&folder).unwrap();
    let before = world.check();
    assert!(before.contains("cannot place TSK-001"), "{before}");
    assert_eq!(outcome(check::check(&Git::new(&folder), None)), before);
}

// ---- The number of children and reads -------------------------------------

/// Not a test of its own: the process that [`judged`] starts, so one judgment
/// alone runs with the Git programs of a fixture.
#[cfg(unix)]
#[test]
fn judge_the_measured_fixture() {
    let Some(root) = std::env::var_os("CODEFLOW_IDS_PARITY_ROOT") else {
        return;
    };
    let id = |name: &str| Oid::from_str(&std::env::var(name).unwrap()).unwrap();
    let root = Path::new(&root);
    let report = if std::env::var_os("CODEFLOW_IDS_PARITY_CHECK").is_some() {
        outcome(check::check(&Git::new(root), None))
    } else {
        merge_rule(
            root,
            id("CODEFLOW_IDS_PARITY_BASE"),
            id("CODEFLOW_IDS_PARITY_HEAD"),
        )
    };
    println!("{report}");
}

/// What `merge_rule`, or the plain check under `CODEFLOW_IDS_PARITY_CHECK`,
/// reports in a process of its own. There a `git` program passes on to Git,
/// and runs `batch` where the last argument is `--batch`. `prepare` sets what
/// `batch` reads.
#[cfg(unix)]
fn judged(world: &World, batch: &str, prepare: impl FnOnce(&mut std::process::Command)) -> String {
    use std::os::unix::fs::PermissionsExt as _;
    let place = tempfile::tempdir().unwrap();
    let wrapper = place.path().join("git");
    std::fs::write(
        &wrapper,
        format!("#!/bin/sh\nfor last; do :; done\nif [ \"$last\" = --batch ]; then\n{batch}\nelse\n  exec \"$CODEFLOW_IDS_PARITY_GIT\" \"$@\"\nfi\n"),
    )
    .unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut path = vec![place.path().to_path_buf()];
    path.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", "judge_the_measured_fixture", "--nocapture"])
        .env("PATH", std::env::join_paths(path).unwrap())
        .env("CODEFLOW_IDS_PARITY_GIT", which::which("git").unwrap())
        .env("CODEFLOW_IDS_PARITY_ROOT", world.root())
        .env("CODEFLOW_IDS_PARITY_BASE", world.base.to_string())
        .env("CODEFLOW_IDS_PARITY_HEAD", world.head.to_string());
    prepare(&mut command);
    let out = command.output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    text
}

/// What the plain check or `merge_rule` reports where the batch child that is
/// asked for `name` ends instead of answering. A child not asked for `name`
/// answers in full.
#[cfg(unix)]
fn ended_at(world: &World, name: &str, plain: bool) -> String {
    let place = tempfile::tempdir().unwrap();
    let ended = place.path().join("ended");
    let text = judged(
        world,
        "  while IFS= read -r line; do\n    if [ \"$line\" = \"$CODEFLOW_IDS_PARITY_END_AT\" ]; then\n      : > \"$CODEFLOW_IDS_PARITY_ENDED\"\n      break\n    fi\n    printf '%s\\n' \"$line\"\n  done | \"$CODEFLOW_IDS_PARITY_GIT\" \"$@\"",
        |command| {
            command
                .env("CODEFLOW_IDS_PARITY_END_AT", name)
                .env("CODEFLOW_IDS_PARITY_ENDED", &ended);
            if plain {
                command.env("CODEFLOW_IDS_PARITY_CHECK", "1");
            }
        },
    );
    assert!(ended.exists(), "no child was asked for {name}: {text}");
    text
}

/// Run `merge_rule` in a process of its own over `tips` distinct code-ref
/// tips. Returns the listing and read children that Git's trace names, and
/// the record blobs they were asked to read, in order.
#[cfg(unix)]
fn measured(tips: usize) -> (usize, Vec<Oid>) {
    let world = World::new();
    for n in 0..tips {
        world.topic(n, if n % 2 == 0 { OTHER } else { TEXT });
    }
    let place = tempfile::tempdir().unwrap();
    let trace = place.path().join("trace.json");
    let requests = place.path().join("requests");
    // Every object request of a batch read goes to a log on its way to Git.
    let text = judged(
        &world,
        "  tee -a \"$CODEFLOW_IDS_PARITY_REQUESTS\" | \"$CODEFLOW_IDS_PARITY_GIT\" \"$@\"",
        |command| {
            command
                .env("GIT_TRACE2_EVENT", &trace)
                .env("CODEFLOW_IDS_PARITY_REQUESTS", &requests);
        },
    );
    assert_eq!(
        text.matches("uniqueness: TSK-001").count(),
        tips.div_ceil(2)
    );
    let children = std::fs::read_to_string(trace)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|event| event["event"] == "start")
        .filter(|event| {
            let args = event["argv"].as_array().unwrap();
            args.iter().any(|arg| arg == "ls-tree" || arg == "cat-file")
        })
        .count();
    let records = [TEXT, OTHER].map(|text| world.blob(text));
    let reads: Vec<Oid> = std::fs::read_to_string(requests)
        .unwrap()
        .lines()
        .filter_map(|name| world.repo.revparse_single(name).ok())
        .map(|object| object.id())
        .filter(|id| records.contains(id))
        .collect();
    eprintln!(
        "AC-9 merge_rule tips={tips} listing/read children={children} record blob reads={}",
        reads.len()
    );
    (children, reads)
}

#[cfg(unix)]
#[test]
fn ac9_merge_rule_alone_has_fixed_children_and_reads_each_blob_once() {
    let (small, small_reads) = measured(5);
    let (large, large_reads) = measured(50);
    assert!(small > 0, "the trace must observe the reads");
    assert_eq!(
        small, large,
        "listing/read children with 5 and with 50 distinct code-ref tips"
    );
    for mut reads in [small_reads, large_reads] {
        let count = reads.len();
        reads.sort();
        reads.dedup();
        assert_eq!(
            (count, reads.len()),
            (2, 2),
            "each record blob is read once"
        );
    }
}
