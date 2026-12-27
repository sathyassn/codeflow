//! Whether a completion of a task has landed on the judged target, and
//! which criteria the target holds for it (SPC-013 R-52, R-119; TSK-234).
//!
//! One judgement answers both questions for every check that asks them:
//! the reopen freeze, the criteria freeze of a task pull request, and the
//! planning amendment's report. Two answers come out of it, and they are
//! kept apart:
//!
//! - **Landing** is evidence. A completion has landed when some commit
//!   reachable from a judged point (the range anchor or a run's criteria
//!   base) holds a version of the task's record that shows a completion: it
//!   is complete, keeps an acceptance block, active or superseded, or
//!   records a reopen. The whole history of the judged points is read,
//!   never only their trees, so a later edit or deletion on the target
//!   never hides a landing. `Planned` needs proof of absence: a complete,
//!   readable history with no overlay, records and trees that read and
//!   parse, and one identity (one id never carried with two uids, and one
//!   record of the task per commit).
//!   A branch or remote-tracking ref outside the range that adds a
//!   completing version only makes the answer unknown.
//! - **Criteria** are authority. They come from the newest version of the
//!   record at the judged points themselves, which a later reviewed
//!   planning amendment may have changed; when the points no longer hold
//!   the record, from the newest version on every line of their history,
//!   which must agree. A landing witness never supplies criteria.
//!
//! Readiness (whether a predecessor is complete now) is not decided here:
//! it reads the current status at the execution base (D3a).

use crate::workgraph::history;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt::Write;
use std::rc::Rc;

use git2::{Oid, Repository};

use super::lifecycle::RecordView;
use super::work_start::RecordKind;

/// A task's identity: its parsed `id` and `uid`, and the file name of its
/// own record, which counts as the task's even when it does not parse.
pub(super) struct Identity {
    id: String,
    uid: Option<String>,
    own_file: String,
}

impl Identity {
    /// An identity from its parts.
    #[cfg(test)]
    pub(super) fn named(id: &str, uid: Option<String>, own_file: &str) -> Self {
        Self {
            id: id.to_string(),
            uid,
            own_file: own_file.to_string(),
        }
    }

    /// The identity `task` carries.
    pub(super) fn of(task: &RecordView) -> Self {
        Self {
            id: task.id.clone(),
            uid: super::acceptance::record_uid(&task.content),
            own_file: super::acceptance::own_file_name(task),
        }
    }
}

/// Whether a completion of the task has landed on the judged target.
pub(super) enum Landing {
    /// A judged point's history holds a version that shows a completion,
    /// at `witness`. Evidence only: it never supplies criteria.
    Landed { witness: Oid },
    /// The whole readable history of the judged points shows no
    /// completion, and no ref outside the range adds one.
    Planned,
    /// The history cannot prove either answer: the reason.
    Unreadable(String),
    /// No judged point shows a landing, but a branch or remote-tracking ref
    /// outside the range adds a version that shows a completion: `commit`,
    /// which `holder` reaches and the range's head does not.
    Elsewhere { holder: String, commit: Oid },
    /// No judged point shows a landing, but a tip of one of the task's
    /// targets that the run is not judged against does: `reference` at
    /// `commit`. Such a tip can be moved here, so it only refuses.
    Unjudged { reference: String, commit: Oid },
}

/// The criteria the judged target holds for the task.
pub(super) enum Authority {
    /// The newest version at the judged points, or in their history when
    /// the points no longer hold the record.
    Held(Box<RecordView>),
    /// No version anywhere in a complete, readable history: a new task.
    Absent,
    /// The versions cannot be told apart or read: the reason.
    Unknown(String),
}

/// One task's judgement ([`RecordStore::judge`]).
pub(super) struct TaskJudgement {
    pub(super) landing: Landing,
    pub(super) criteria: Authority,
    /// The source of the criteria, kept apart from the run's policy authority.
    pub(super) criteria_source: String,
    /// Whether the criteria are unknown only because versions compete, with
    /// no doubt in the whole history of any point that holds one
    /// ([`Disagreement::Diverged`], TSK-1605).
    pub(super) diverged: bool,
}

impl TaskJudgement {
    /// A judgement that cannot be made: both answers unknown, for `reason`.
    pub(super) fn unreadable(reason: String) -> Self {
        Self {
            landing: Landing::Unreadable(reason.clone()),
            criteria_source: format!("criteria authority unreadable: {reason}"),
            criteria: Authority::Unknown(reason),
            diverged: false,
        }
    }

    /// Whether the landing answer is unknown (anything but landed or
    /// planned): a criteria change is refused, and nothing else.
    pub(super) fn landing_unknown(&self) -> Option<String> {
        match &self.landing {
            Landing::Landed { .. } | Landing::Planned => None,
            Landing::Unreadable(reason) => Some(reason.clone()),
            Landing::Elsewhere { holder, commit } => Some(format!(
                "`{holder}` records a completion of this task outside this range (commit {commit:.9} adds or changes its record)"
            )),
            Landing::Unjudged { reference, commit } => Some(format!(
                "`{reference}` (commit {commit:.9}) records a completion of this task, but it is not the target this run is judged against"
            )),
        }
    }
}

/// What the run reads outside its judged points: refs that can only refuse.
pub(super) struct Outside<'a> {
    /// The range's head, whose own history never counts as outside.
    pub(super) head: Oid,
    /// Tips of the task's targets that the run is not judged against.
    pub(super) tips: &'a [(String, Oid)],
    /// The completion this range recovered, when it recovered one: a tip
    /// that reaches it holds this range's completion beyond the judged
    /// target.
    pub(super) at: Option<Oid>,
    /// Bases the range reaches beyond its anchor (its own history): read
    /// only for a record that does not parse.
    pub(super) own: &'a [Oid],
    /// The remote-tracking ref the run replaces, by its full name and the
    /// exact tip it must still have (TSK-350 AC-4, AC-5): the old head a
    /// push names for its destination, or the judged branch's own remote
    /// copy. Its completions are the state the push removes, so the ref is
    /// left out of the refs that make a landing unknown, and only while it
    /// is still at that tip. A commit another ref also reaches still counts.
    pub(super) replaced: Option<&'a Replaced>,
}

/// A remote-tracking ref a run replaces, by full name and exact tip.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Replaced {
    /// The full ref name, `refs/remotes/<remote>/<branch>`.
    pub name: Vec<u8>,
    /// The tip the ref must still point at to be left out.
    pub tip: Oid,
}

impl Replaced {
    /// The remote-tracking ref of `branch` for the one configured remote
    /// whose URL is exactly `url`, at the tip it has now: the destination's
    /// own copy of the branch. `Ok(None)` when no remote or more than one
    /// has that URL, or the ref does not exist.
    ///
    /// # Errors
    ///
    /// Returns why the repository, a remote or the ref cannot be read, or
    /// that a remote's name is not UTF-8; the caller then sets nothing
    /// aside.
    pub fn tracking(
        repo_root: &std::path::Path,
        url: &str,
        branch: &str,
    ) -> Result<Option<Self>, String> {
        let repo = Repository::discover(repo_root).map_err(|error| error.to_string())?;
        let mut matching: Vec<String> = Vec::new();
        for name in crate::git::name::remote_names(&repo).map_err(|error| error.to_string())? {
            let name = std::str::from_utf8(name.bytes())
                .map_err(|_| format!("remote {} is not UTF-8", name.display()))?;
            let remote = repo.find_remote(name).map_err(|error| error.to_string())?;
            if remote.url_bytes() == url.as_bytes() {
                matching.push(name.to_string());
            }
        }
        let [remote] = matching.as_slice() else {
            return Ok(None);
        };
        let name = format!("refs/remotes/{remote}/{branch}");
        let reference = match repo.find_reference(&name) {
            Ok(reference) => reference,
            Err(error) if error.code() == git2::ErrorCode::NotFound => return Ok(None),
            Err(error) => return Err(error.to_string()),
        };
        let tip = reference
            .peel_to_commit()
            .map_err(|error| error.to_string())?
            .id();
        Ok(Some(Self {
            name: name.into_bytes(),
            tip,
        }))
    }
}

/// What one tree holds of one task.
#[derive(Clone, Default)]
struct Held {
    /// Each record that is the task, as its blob and parsed record: one
    /// per path, so two copies of one record count as two. The record is
    /// the store's shared parse of that path and blob, so every tree that
    /// holds the same file points at one allocation instead of a copy.
    records: Vec<(Oid, Rc<RecordView>)>,
    /// The uids the records carrying the task's id hold.
    uids: BTreeSet<String>,
    /// Why the tree's answer cannot be trusted, when it cannot: a record
    /// that may be the task does not parse, or the identity is ambiguous.
    doubt: Option<String>,
}

/// Why the judged points agree on no version ([`RecordStore::agreed`]).
enum Disagreement {
    /// The points hold competing versions, or an absent point's history
    /// holds an earlier version with other criteria, and the whole history
    /// of each holding point was read with no unreadable or ambiguous record.
    Diverged(String),
    /// Anything else: a doubt, or history that cannot be read or cannot
    /// tell which version an absent point keeps.
    Unproved(String),
}

/// One task file as the store parsed it, shared by every tree and task
/// that holds it, so a lookup copies a pointer, never the record.
#[derive(Clone)]
enum Read {
    /// It parses as a task record, with the uid its frontmatter carries.
    Parsed(Rc<RecordView>, Option<Rc<str>>),
    /// It does not parse.
    Broken,
}

/// Lightweight frontmatter classification of one task blob, parsed once per
/// blob OID across the entire run without allocating criteria or body text.
#[derive(Clone)]
enum BlobMeta {
    /// Valid task record with parsed `id` and optional `uid`.
    Valid { id: Rc<str>, uid: Option<Rc<str>> },
    /// Missing blob or invalid UTF-8: causes doubt for every task.
    Unreadable,
    /// Valid UTF-8 that fails `RecordView::parse`: causes doubt only for tasks
    /// whose own file or `may_spell` matches.
    Broken,
}

/// Inverted task index of one `project-management` tree, built once per tree
/// OID and shared across every task queried against that tree: what the
/// exact reading of that tree says for any id is a lookup here. Entries are
/// slots into the store's table of task files ([`RecordStore::slot`]), so a
/// run that reads every tree of a long history keeps 8 bytes per task file
/// and list for each distinct tree, never its paths (TSK-1835).
struct TreeTaskIndex {
    /// `(id, slot)` for each file whose frontmatter names an id, sorted by
    /// the id's symbol and in tree order within one id.
    by_id: Box<[(u32, u32)]>,
    /// `(uid, slot)` for each file that also names a uid, sorted likewise.
    by_uid: Box<[(u32, u32)]>,
    /// The first task file in tree order that cannot be read.
    unreadable: Option<u32>,
    /// Each task file that does not parse, in tree order.
    broken: Box<[u32]>,
}

/// The slots `list` holds for `symbol`, in tree order.
fn slots_for(list: &[(u32, u32)], symbol: u32) -> impl Iterator<Item = u32> + '_ {
    let start = list.partition_point(|(held, _)| *held < symbol);
    list[start..]
        .iter()
        .take_while(move |(held, _)| *held == symbol)
        .map(|(_, slot)| *slot)
}

/// The commits one topological walk yields, newest first, and why it
/// stopped before the end, when it did ([`RecordStore::order`]).
struct Order {
    commits: Vec<Oid>,
    end: Option<String>,
}

/// Walk orders kept at once beyond those that hide nothing; a task's own
/// walks past its holders hide commits only it names.
const ORDERS_KEPT: usize = 64;

/// Single-pass inverted summary of every task blob reachable from a set of
/// judged tips (`hide.is_empty()`), used to answer absence and clean-history
/// queries in O(1) across all tasks of a run (TSK-1760).
struct HistorySummary {
    /// True when any commit hits a shallow boundary, fails tree listing, or
    /// holds an unreadable/broken task blob; callers fall back to the exact
    /// per-commit walk so every refusal message is preserved verbatim.
    has_anomaly: bool,
    ids_seen: HashSet<Rc<str>>,
    uids_seen: HashSet<Rc<str>>,
    uids_by_id: HashMap<Rc<str>, BTreeSet<Rc<str>>>,
    blobs_by_id: HashMap<Rc<str>, HashSet<Oid>>,
    blobs_by_uid: HashMap<Rc<str>, HashSet<Oid>>,
    paths_by_id: HashMap<Rc<str>, HashSet<String>>,
    paths_by_uid: HashMap<Rc<str>, HashSet<String>>,
}

/// Cached index of outside-ref commits (`all_refs ^head`) that introduce or
/// modify a completing task blob, built once per `(head, replaced)` pair.
struct OutsideIndex {
    refs: Vec<(crate::git::GitName, String, Oid)>,
    /// Completing commits in `TOPOLOGICAL | REVERSE` order, indexed by id/uid.
    by_id: HashMap<Rc<str>, Vec<Oid>>,
    by_uid: HashMap<Rc<str>, Vec<Oid>>,
    /// Position of each completing commit in `TOPOLOGICAL | REVERSE` order.
    order: HashMap<Oid, usize>,
}

/// One run's reading of record history: trees, task entries and parsed
/// records are read once per object and shared by every task judged.
pub(super) struct RecordStore<'r> {
    repo: &'r Repository,
    /// Task entries (path, blob) per `project-management` tree, shared so
    /// a lookup copies a pointer, never the list.
    entries: HashMap<Oid, Rc<[(String, Oid)]>>,
    /// Each task file's text, by blob (`None` when it cannot be read).
    texts: HashMap<Oid, Option<Rc<str>>>,
    /// Lightweight frontmatter `(id, uid)` classification per blob OID.
    blob_meta: HashMap<Oid, BlobMeta>,
    /// Cached `shows_completion` result per valid task blob OID.
    blob_completes: HashMap<Oid, bool>,
    /// Each task file parsed, by path and blob.
    read: HashMap<(String, Oid), Read>,
    /// Inverted task index per `project-management` tree OID.
    tree_indexes: HashMap<Oid, Rc<TreeTaskIndex>>,
    /// Cached `project-management` subtree OID per commit.
    pm_trees: HashMap<Oid, Option<Oid>>,
    /// What each `project-management` tree holds of each task identity.
    held: HashMap<(Oid, String, Option<String>), Held>,
    /// Per task identity, whether each blob may spell it ([`may_spell`]).
    spells: HashMap<(String, Option<String>), HashMap<Oid, bool>>,
    /// Why no history read here is complete, when it is not.
    overlay: Option<String>,
    /// The commits a shallow clone's history is cut at.
    boundary: HashSet<Oid>,
    /// Every introduction of a version in a holder's history for one task
    /// ([`RecordStore::introductions`]), or why it cannot be read, so each
    /// task's history is walked once per holder and version in a run. One
    /// store judges every task of a run, so the key carries the task's
    /// whole identity: another task's proof never answers (SEC-306-03).
    introduced: HashMap<Traced, Result<Vec<Oid>, String>>,
    /// Single-pass history summaries keyed by canonical sorted tip list.
    history_summaries: HashMap<Vec<Oid>, Rc<HistorySummary>>,
    /// Outside-ref completion indexes keyed by `(head, replaced)`.
    outside_indexes: HashMap<(Oid, Option<Replaced>), Result<Rc<OutsideIndex>, String>>,
    /// Each name a tree index refers to (path, id or uid), by symbol.
    names: Vec<Rc<str>>,
    /// The symbol of each name in `names`.
    symbols: HashMap<Rc<str>, u32>,
    /// Each task file seen in a tree index, as path symbol and blob.
    slots: Vec<(u32, Oid)>,
    /// The slot of each `(path symbol, blob)` in `slots`.
    slot_of: HashMap<(u32, Oid), u32>,
    /// The commits of each topological walk, by `(push, hide)`.
    orders: HashMap<(Vec<Oid>, Vec<Oid>), Rc<Order>>,
    /// Test only: tree indexes and walk orders built.
    #[cfg(test)]
    tree_reads: usize,
    #[cfg(test)]
    order_builds: usize,
    /// Test only: build a fresh walk on every use, as before orders were
    /// kept, to compare the two.
    #[cfg(test)]
    fresh_walks: bool,
}

impl<'r> RecordStore<'r> {
    /// A store over `repo`. A shallow boundary that cannot be read, or a
    /// history overlay (a graft file or a replace ref, wherever git reads
    /// them), makes every proof of absence unknown.
    pub(super) fn new(repo: &'r Repository) -> Self {
        let (boundary, boundary_problem) = match super::release_line::shallow_boundary(repo) {
            Ok(boundary) => (boundary, None),
            Err(reason) => (
                HashSet::new(),
                Some(format!("cannot verify history: {reason}")),
            ),
        };
        let overlay = history::check(repo)
            .err()
            .map(|error| error.to_string())
            .or(boundary_problem);
        Self {
            repo,
            entries: HashMap::new(),
            texts: HashMap::new(),
            blob_meta: HashMap::new(),
            blob_completes: HashMap::new(),
            read: HashMap::new(),
            tree_indexes: HashMap::new(),
            pm_trees: HashMap::new(),
            held: HashMap::new(),
            spells: HashMap::new(),
            overlay,
            boundary,
            introduced: HashMap::new(),
            history_summaries: HashMap::new(),
            outside_indexes: HashMap::new(),
            names: Vec::new(),
            symbols: HashMap::new(),
            slots: Vec::new(),
            slot_of: HashMap::new(),
            orders: HashMap::new(),
            #[cfg(test)]
            tree_reads: 0,
            #[cfg(test)]
            order_builds: 0,
            #[cfg(test)]
            fresh_walks: false,
        }
    }

    /// The symbol of `name`, given once per run.
    fn symbol(&mut self, name: &str) -> u32 {
        if let Some(&symbol) = self.symbols.get(name) {
            return symbol;
        }
        let symbol = u32::try_from(self.names.len()).expect("fewer than 2^32 names in one run");
        let name: Rc<str> = Rc::from(name);
        self.names.push(Rc::clone(&name));
        self.symbols.insert(name, symbol);
        symbol
    }

    /// The slot of the task file `path` with `blob`, given once per run.
    fn slot(&mut self, path: &str, blob: Oid) -> u32 {
        let key = (self.symbol(path), blob);
        if let Some(&slot) = self.slot_of.get(&key) {
            return slot;
        }
        let slot = u32::try_from(self.slots.len()).expect("fewer than 2^32 task files in one run");
        self.slots.push(key);
        self.slot_of.insert(key, slot);
        slot
    }

    /// The path and blob of `slot`.
    fn slot_entry(&self, slot: u32) -> (Rc<str>, Oid) {
        let (path, blob) = self.slots[slot as usize];
        (Rc::clone(&self.names[path as usize]), blob)
    }

    /// The commits a topological walk from `push`, hiding `hide`, yields,
    /// newest first, and the refusal it stops at, read once per run for
    /// each `(push, hide)` and shared by every task. Each use first makes
    /// the commit-graph check that starts a fresh walk, so a change to that
    /// metadata refuses as the fresh walk would.
    fn order(&mut self, push: &[Oid], hide: &[Oid]) -> Rc<Order> {
        let unreadable =
            |error: git2::Error| format!("cannot read the history: {}", error.message());
        if let Err(error) = history::check(self.repo) {
            return Rc::new(Order {
                commits: Vec::new(),
                end: Some(unreadable(error)),
            });
        }
        let key = (push.to_vec(), hide.to_vec());
        #[cfg(test)]
        let kept = !self.fresh_walks;
        #[cfg(not(test))]
        let kept = true;
        if let Some(order) = self.orders.get(&key).filter(|_| kept) {
            return Rc::clone(order);
        }
        #[cfg(test)]
        {
            self.order_builds += 1;
        }
        let mut order = Order {
            commits: Vec::new(),
            end: None,
        };
        let walk = history::revwalk(self.repo).and_then(|mut walk| {
            walk.set_sorting(git2::Sort::TOPOLOGICAL)?;
            for point in push {
                walk.push(*point)?;
            }
            for point in hide {
                walk.hide(*point)?;
            }
            Ok(walk)
        });
        match walk {
            Ok(walk) => {
                for commit in walk {
                    match commit {
                        Ok(commit) => order.commits.push(commit),
                        Err(error) => {
                            order.end = Some(unreadable(error));
                            break;
                        }
                    }
                }
            }
            Err(error) => order.end = Some(unreadable(error)),
        }
        let order = Rc::new(order);
        if self.orders.len() >= ORDERS_KEPT {
            self.orders.retain(|(_, hide), _| hide.is_empty());
        }
        self.orders.insert(key, Rc::clone(&order));
        order
    }

    fn pm_tree_of(&mut self, commit: Oid) -> Result<Option<Oid>, String> {
        if let Some(&cached) = self.pm_trees.get(&commit) {
            return Ok(cached);
        }
        let tree = self
            .repo
            .find_commit(commit)
            .and_then(|commit| commit.tree())
            .map_err(|error| format!("cannot read the tree of {commit}: {}", error.message()))?;
        let pm = tree
            .get_name("project-management")
            .filter(|entry| entry.kind() == Some(git2::ObjectType::Tree))
            .map(|entry| entry.id());
        self.pm_trees.insert(commit, pm);
        Ok(pm)
    }

    fn blob_meta(&mut self, blob: Oid) -> BlobMeta {
        if let Some(meta) = self.blob_meta.get(&blob) {
            return meta.clone();
        }
        let meta = match self.text(blob) {
            None => BlobMeta::Unreadable,
            Some(text) => match RecordView::parse_id_and_uid(RecordKind::Task, &text) {
                Ok((id, uid)) => BlobMeta::Valid {
                    id: Rc::from(id),
                    uid: uid.map(Rc::from),
                },
                Err(_) => BlobMeta::Broken,
            },
        };
        self.blob_meta.insert(blob, meta.clone());
        meta
    }

    fn blob_shows_completion(&mut self, blob: Oid, path: &str) -> bool {
        if let Some(&known) = self.blob_completes.get(&blob) {
            return known;
        }
        let Some(text) = self.text(blob) else {
            return false;
        };
        let shows = match self.read(path, blob, &text) {
            Read::Parsed(record, _) => super::acceptance::shows_completion(&record),
            Read::Broken => false,
        };
        self.blob_completes.insert(blob, shows);
        shows
    }

    fn tree_index_of(&mut self, commit: Oid, records: Oid) -> Result<Rc<TreeTaskIndex>, String> {
        if let Some(index) = self.tree_indexes.get(&records) {
            return Ok(Rc::clone(index));
        }
        // Listed without keeping the list: the index keeps all it needs.
        let entries = self.list_entries(commit, records)?;
        #[cfg(test)]
        {
            self.tree_reads += 1;
        }
        let mut by_id = Vec::new();
        let mut by_uid = Vec::new();
        let mut unreadable = None;
        let mut broken = Vec::new();
        for (path, blob) in &entries {
            let slot = self.slot(path, *blob);
            match self.blob_meta(*blob) {
                BlobMeta::Valid { id, uid } => {
                    by_id.push((self.symbol(&id), slot));
                    if let Some(uid) = uid {
                        by_uid.push((self.symbol(&uid), slot));
                    }
                }
                BlobMeta::Unreadable => {
                    unreadable.get_or_insert(slot);
                }
                BlobMeta::Broken => broken.push(slot),
            }
        }
        // A stable sort keeps tree order within one id.
        by_id.sort_by_key(|(symbol, _)| *symbol);
        by_uid.sort_by_key(|(symbol, _)| *symbol);
        let index = Rc::new(TreeTaskIndex {
            by_id: by_id.into(),
            by_uid: by_uid.into(),
            unreadable,
            broken: broken.into(),
        });
        self.tree_indexes.insert(records, Rc::clone(&index));
        Ok(index)
    }

    /// Cached equivalent of `acceptance::presence_at`: any unreadable or
    /// unparseable task record in the tree makes the answer `Unreadable`,
    /// otherwise looks up `(id, uid)` in O(1) via [`TreeTaskIndex`].
    pub(super) fn presence_at(
        &mut self,
        at: Oid,
        id: &str,
        uid: Option<&str>,
    ) -> super::acceptance::Presence {
        let Ok(pm) = self.pm_tree_of(at) else {
            return super::acceptance::Presence::Unreadable;
        };
        let Some(records) = pm else {
            return super::acceptance::Presence::Absent;
        };
        let Ok(index) = self.tree_index_of(at, records) else {
            return super::acceptance::Presence::Unreadable;
        };
        if index.unreadable.is_some() || !index.broken.is_empty() {
            return super::acceptance::Presence::Unreadable;
        }
        let first = |list: &[(u32, u32)], name: &str| {
            self.symbols
                .get(name)
                .and_then(|symbol| slots_for(list, *symbol).next())
        };
        let found =
            first(&index.by_id, id).or_else(|| uid.and_then(|uid| first(&index.by_uid, uid)));
        let Some(slot) = found else {
            return super::acceptance::Presence::Absent;
        };
        let (path, blob) = self.slot_entry(slot);
        let Some(text) = self.text(blob) else {
            return super::acceptance::Presence::Unreadable;
        };
        match self.read(&path, blob, &text) {
            Read::Parsed(record, _) => {
                super::acceptance::Presence::Present(Box::new((*record).clone()))
            }
            Read::Broken => super::acceptance::Presence::Unreadable,
        }
    }

    /// What the tree at `commit` holds of the task.
    ///
    /// # Errors
    ///
    /// Returns a message when the commit or its tree cannot be read.
    fn held_at(&mut self, commit: Oid, task: &Identity) -> Result<Held, String> {
        let Some(records) = self.pm_tree_of(commit)? else {
            return Ok(Held::default());
        };
        let key = (records, task.id.clone(), task.uid.clone());
        if let Some(held) = self.held.get(&key) {
            return Ok(held.clone());
        }
        let tree_index = self.tree_index_of(commit, records)?;
        let mut held = Held::default();
        if let Some(slot) = tree_index.unreadable {
            let (path, _) = self.slot_entry(slot);
            held.doubt.get_or_insert(format!(
                "{path} at {commit} cannot be read, so whether it is this task cannot be told"
            ));
        }
        if held.doubt.is_none() && !tree_index.broken.is_empty() {
            let identity = (task.id.clone(), task.uid.clone());
            let mut spells = self.spells.remove(&identity).unwrap_or_default();
            for slot in &tree_index.broken {
                let (path, blob) = self.slot_entry(*slot);
                let blob = &blob;
                let own = path
                    .rsplit('/')
                    .next()
                    .is_some_and(|name| name.eq_ignore_ascii_case(&task.own_file));
                let Some(text) = self.text(*blob) else {
                    held.doubt.get_or_insert(format!(
                        "{path} at {commit} cannot be read, so whether it is this task cannot be told"
                    ));
                    break;
                };
                let spelled = *spells
                    .entry(*blob)
                    .or_insert_with(|| may_spell(&text, task));
                if own || spelled {
                    held.doubt.get_or_insert(format!(
                        "{path} at {commit} does not parse, so whether it is this task cannot be told"
                    ));
                    break;
                }
            }
            self.spells.insert(identity, spells);
        }
        // Collect matching valid entries from `by_id` and `by_uid` without
        // scanning unrelated task files in this tree.
        let mut matches: Vec<(u32, bool, Option<Rc<str>>)> = Vec::new();
        if let Some(symbol) = self.symbols.get(task.id.as_str()).copied() {
            for slot in slots_for(&tree_index.by_id, symbol) {
                let (_, blob) = self.slot_entry(slot);
                let uid = match self.blob_meta(blob) {
                    BlobMeta::Valid { uid, .. } => uid,
                    BlobMeta::Unreadable | BlobMeta::Broken => None,
                };
                matches.push((slot, true, uid));
            }
        }
        if let Some(task_uid) = task.uid.as_deref() {
            if let Some(symbol) = self.symbols.get(task_uid).copied() {
                for slot in slots_for(&tree_index.by_uid, symbol) {
                    let (_, blob) = self.slot_entry(slot);
                    let other_id = match self.blob_meta(blob) {
                        BlobMeta::Valid { id, .. } => id.as_ref() != task.id.as_str(),
                        BlobMeta::Unreadable | BlobMeta::Broken => true,
                    };
                    if other_id && !matches.iter().any(|(held, _, _)| *held == slot) {
                        matches.push((slot, false, Some(Rc::from(task_uid))));
                    }
                }
            }
        }
        for (slot, same_id, uid) in matches {
            let (path, blob) = self.slot_entry(slot);
            let Some(text) = self.text(blob) else {
                held.doubt.get_or_insert(format!(
                    "{path} at {commit} cannot be read, so whether it is this task cannot be told"
                ));
                continue;
            };
            match self.read(&path, blob, &text) {
                Read::Parsed(record, parsed_uid) => {
                    if same_id {
                        let uid_ref = parsed_uid.as_deref().or(uid.as_deref());
                        if uid_ref.is_some() && task.uid.is_some() && uid_ref != task.uid.as_deref()
                        {
                            held.doubt.get_or_insert(format!(
                                "{path} at {commit} carries the id {} with another uid, so which task it is cannot be told",
                                task.id
                            ));
                        }
                        held.uids.extend(uid_ref.map(str::to_string));
                    }
                    held.records.push((blob, Rc::clone(&record)));
                }
                Read::Broken => {
                    held.doubt.get_or_insert(format!(
                        "{path} at {commit} does not parse, so whether it is this task cannot be told"
                    ));
                }
            }
        }
        if held.records.len() > 1 {
            held.doubt.get_or_insert(format!(
                "{commit} holds {} records of {}, so which one is the task cannot be told",
                held.records.len(),
                task.id
            ));
        }
        // A tree that holds nothing of the task is a few lookups to read
        // again; keeping that answer would grow with trees times tasks.
        if !held.records.is_empty() || !held.uids.is_empty() || held.doubt.is_some() {
            self.held.insert(key, held.clone());
        }
        Ok(held)
    }

    /// Build or fetch the single-pass [`HistorySummary`] for `tips` (`hide` empty).
    fn history_summary(&mut self, tips: &[Oid]) -> Rc<HistorySummary> {
        let mut key: Vec<Oid> = tips.to_vec();
        key.sort();
        key.dedup();
        if let Some(summary) = self.history_summaries.get(&key) {
            return Rc::clone(summary);
        }
        let summary = Rc::new(self.build_history_summary(&key));
        self.history_summaries.insert(key, Rc::clone(&summary));
        summary
    }

    #[allow(clippy::too_many_lines)]
    fn build_history_summary(&mut self, tips: &[Oid]) -> HistorySummary {
        let mut summary = HistorySummary {
            has_anomaly: false,
            ids_seen: HashSet::new(),
            uids_seen: HashSet::new(),
            uids_by_id: HashMap::new(),
            blobs_by_id: HashMap::new(),
            blobs_by_uid: HashMap::new(),
            paths_by_id: HashMap::new(),
            paths_by_uid: HashMap::new(),
        };
        let Ok(mut walk) = history::revwalk(self.repo) else {
            summary.has_anomaly = true;
            return summary;
        };
        for tip in tips {
            if walk.push(*tip).is_err() {
                summary.has_anomaly = true;
                return summary;
            }
        }
        let mut commits = Vec::new();
        for item in walk {
            let Ok(commit) = item else {
                summary.has_anomaly = true;
                return summary;
            };
            if self.boundary.contains(&commit) {
                summary.has_anomaly = true;
                return summary;
            }
            commits.push(commit);
        }
        let record_blob =
            |store: &mut Self, summary: &mut HistorySummary, path: &str, blob: Oid| -> bool {
                match store.blob_meta(blob) {
                    BlobMeta::Valid { id, uid } => {
                        summary.ids_seen.insert(Rc::clone(&id));
                        summary
                            .blobs_by_id
                            .entry(Rc::clone(&id))
                            .or_default()
                            .insert(blob);
                        summary
                            .paths_by_id
                            .entry(Rc::clone(&id))
                            .or_default()
                            .insert(path.to_string());
                        if let Some(uid) = uid {
                            summary.uids_seen.insert(Rc::clone(&uid));
                            summary
                                .uids_by_id
                                .entry(Rc::clone(&id))
                                .or_default()
                                .insert(Rc::clone(&uid));
                            summary
                                .blobs_by_uid
                                .entry(Rc::clone(&uid))
                                .or_default()
                                .insert(blob);
                            summary
                                .paths_by_uid
                                .entry(uid)
                                .or_default()
                                .insert(path.to_string());
                        }
                        true
                    }
                    BlobMeta::Unreadable | BlobMeta::Broken => {
                        summary.has_anomaly = true;
                        false
                    }
                }
            };
        // Seed from each tip's full task entries (catches unreadable task dirs
        // and every file currently present at the tips).
        let mut seen_pms: HashSet<Option<Oid>> = HashSet::new();
        for &tip in tips {
            let Ok(pm) = self.pm_tree_of(tip) else {
                summary.has_anomaly = true;
                return summary;
            };
            if !seen_pms.insert(pm) {
                continue;
            }
            if let Some(pm_oid) = pm {
                let Ok(entries) = self.entries_of(tip, pm_oid) else {
                    summary.has_anomaly = true;
                    return summary;
                };
                for (path, blob) in entries.iter() {
                    if !record_blob(self, &mut summary, path, *blob) {
                        return summary;
                    }
                }
            }
        }
        // Diff only `project-management/` across commits whose `pm_tree` changed
        // relative to their first parent (or root commits).
        for commit_oid in commits {
            let Ok(commit_pm) = self.pm_tree_of(commit_oid) else {
                summary.has_anomaly = true;
                return summary;
            };
            let Ok(commit) = self.repo.find_commit(commit_oid) else {
                summary.has_anomaly = true;
                return summary;
            };
            let Ok(parent_list) = history::parents(self.repo, &commit) else {
                summary.has_anomaly = true;
                return summary;
            };
            let first_parent_pm = if let Some(&parent) = parent_list.first() {
                let Ok(pm) = self.pm_tree_of(parent) else {
                    summary.has_anomaly = true;
                    return summary;
                };
                pm
            } else {
                None
            };
            if commit_pm == first_parent_pm {
                continue;
            }
            let Ok(parent_tree) = first_parent_pm
                .map(|id| self.repo.find_tree(id))
                .transpose()
            else {
                summary.has_anomaly = true;
                return summary;
            };
            let Ok(commit_tree) = commit_pm.map(|id| self.repo.find_tree(id)).transpose() else {
                summary.has_anomaly = true;
                return summary;
            };
            let Ok(diff) =
                self.repo
                    .diff_tree_to_tree(parent_tree.as_ref(), commit_tree.as_ref(), None)
            else {
                summary.has_anomaly = true;
                return summary;
            };
            for delta in diff.deltas() {
                for (present, file) in [
                    (delta.status() != git2::Delta::Added, delta.old_file()),
                    (delta.status() != git2::Delta::Deleted, delta.new_file()),
                ] {
                    if !present {
                        continue;
                    }
                    let Some(rel_bytes) = file.path_bytes() else {
                        continue;
                    };
                    match task_path_from_pm_rel(rel_bytes) {
                        TaskRelPath::NotTask => {}
                        TaskRelPath::NonUtf8Epic => {
                            summary.has_anomaly = true;
                            return summary;
                        }
                        TaskRelPath::Task(full_path) => {
                            if !record_blob(self, &mut summary, &full_path, file.id()) {
                                return summary;
                            }
                        }
                    }
                }
            }
        }
        summary
    }

    fn outside_index(
        &mut self,
        head: Oid,
        replaced: Option<&Replaced>,
    ) -> Result<Rc<OutsideIndex>, String> {
        let key = (head, replaced.cloned());
        if let Some(cached) = self.outside_indexes.get(&key) {
            return cached.clone();
        }
        let built = self.build_outside_index(head, replaced);
        self.outside_indexes.insert(key, built.clone());
        built
    }

    #[allow(clippy::too_many_lines)]
    fn build_outside_index(
        &mut self,
        head: Oid,
        replaced: Option<&Replaced>,
    ) -> Result<Rc<OutsideIndex>, String> {
        let unreadable =
            |error: git2::Error| format!("cannot read the branches of this clone: {error}");
        let mut refs = Vec::new();
        for reference in self.repo.references().map_err(unreadable)? {
            let reference = reference.map_err(unreadable)?;
            let name = crate::git::name::reference_name(&reference);
            let tracked = name.starts_with(b"refs/heads/") || name.starts_with(b"refs/remotes/");
            if !tracked || reference.kind() == Some(git2::ReferenceType::Symbolic) {
                continue;
            }
            let commit = reference.peel_to_commit().map_err(unreadable)?;
            if replaced.is_some_and(|replaced| {
                name.bytes() == replaced.name.as_slice() && commit.id() == replaced.tip
            }) {
                continue;
            }
            let short = crate::git::name::reference_shorthand(&reference)
                .display()
                .to_string();
            refs.push((name, short, commit.id()));
        }
        refs.sort();
        let mut walk = history::revwalk(self.repo).map_err(unreadable)?;
        walk.set_sorting(git2::Sort::TOPOLOGICAL | git2::Sort::REVERSE)
            .map_err(unreadable)?;
        for (_, _, tip) in &refs {
            walk.push(*tip).map_err(unreadable)?;
        }
        walk.hide(head).map_err(unreadable)?;
        let commits = walk.collect::<Result<Vec<_>, _>>().map_err(unreadable)?;
        let mut by_id: HashMap<Rc<str>, Vec<Oid>> = HashMap::new();
        let mut uid_commits: HashMap<Rc<str>, Vec<Oid>> = HashMap::new();
        let mut order: HashMap<Oid, usize> = HashMap::new();
        for (idx, commit_oid) in commits.into_iter().enumerate() {
            let commit_pm = self.pm_tree_of(commit_oid)?;
            let Some(commit_pm_oid) = commit_pm else {
                continue;
            };
            let commit = self.repo.find_commit(commit_oid).map_err(unreadable)?;
            let parent_list = history::parents(self.repo, &commit).map_err(unreadable)?;
            // If any parent has the identical `project-management` tree, every
            // task blob at `commit` is inherited from that parent.
            let mut parent_pms = Vec::with_capacity(parent_list.len());
            let mut matches_parent = false;
            for parent in &parent_list {
                let p_pm = self.pm_tree_of(*parent)?;
                if p_pm == Some(commit_pm_oid) {
                    matches_parent = true;
                    break;
                }
                parent_pms.push(p_pm);
            }
            if matches_parent {
                continue;
            }
            // Validate task_entries_in when diffing against first parent (so
            // non-UTF-8 epic dirs or missing trees fail closed identically).
            let first_pm = parent_pms.first().copied().flatten();
            let parent_tree = first_pm
                .map(|id| self.repo.find_tree(id))
                .transpose()
                .map_err(|error| {
                    format!(
                        "cannot read the records at {commit_oid}: {}",
                        error.message()
                    )
                })?;
            let commit_tree = self.repo.find_tree(commit_pm_oid).map_err(|error| {
                format!(
                    "cannot read the records at {commit_oid}: {}",
                    error.message()
                )
            })?;
            let diff = self
                .repo
                .diff_tree_to_tree(parent_tree.as_ref(), Some(&commit_tree), None)
                .map_err(|error| {
                    format!(
                        "cannot read the records at {commit_oid}: {}",
                        error.message()
                    )
                })?;
            for delta in diff.deltas() {
                if delta.status() == git2::Delta::Deleted {
                    continue;
                }
                let new_file = delta.new_file();
                let Some(rel_bytes) = new_file.path_bytes() else {
                    continue;
                };
                let full_path = match task_path_from_pm_rel(rel_bytes) {
                    TaskRelPath::NotTask => continue,
                    TaskRelPath::NonUtf8Epic => {
                        let name = crate::git::GitName::from_bytes(b"project-management/")
                            .joined(rel_bytes);
                        return Err(format!(
                            "cannot read the records at {commit_oid}: the task record {} is in an epic directory whose name is not UTF-8, so its task records cannot be read",
                            name.display()
                        ));
                    }
                    TaskRelPath::Task(full_path) => full_path,
                };
                let blob = new_file.id();
                if let BlobMeta::Valid { id, uid } = self.blob_meta(blob) {
                    if self.blob_shows_completion(blob, &full_path) {
                        order.entry(commit_oid).or_insert(idx);
                        let list = by_id.entry(id).or_default();
                        if list.last() != Some(&commit_oid) {
                            list.push(commit_oid);
                        }
                        if let Some(uid) = uid {
                            let ulist = uid_commits.entry(uid).or_default();
                            if ulist.last() != Some(&commit_oid) {
                                ulist.push(commit_oid);
                            }
                        }
                    }
                }
            }
        }
        Ok(Rc::new(OutsideIndex {
            refs,
            by_id,
            by_uid: uid_commits,
            order,
        }))
    }

    /// The task entries of the `project-management` tree `records` at
    /// `commit`, listed once per tree and shared by every later lookup.
    ///
    /// # Errors
    ///
    /// Returns a message when the tree or its entries cannot be read.
    fn entries_of(&mut self, commit: Oid, records: Oid) -> Result<Rc<[(String, Oid)]>, String> {
        if let Some(entries) = self.entries.get(&records) {
            return Ok(Rc::clone(entries));
        }
        let found: Rc<[(String, Oid)]> = self.list_entries(commit, records)?.into();
        self.entries.insert(records, Rc::clone(&found));
        Ok(found)
    }

    /// The task entries of the `project-management` tree `records` at
    /// `commit`, listed afresh.
    ///
    /// # Errors
    ///
    /// Returns a message when the tree or its entries cannot be read.
    fn list_entries(&self, commit: Oid, records: Oid) -> Result<Vec<(String, Oid)>, String> {
        let tree = self
            .repo
            .find_tree(records)
            .map_err(|error| format!("cannot read the records at {commit}: {}", error.message()))?;
        super::acceptance::task_entries_in(self.repo, &tree)
            .map_err(|reason| format!("cannot read the records at {commit}: {reason}"))
    }

    /// The text of `blob`, read once per run; `None` when the object
    /// cannot be read or is not UTF-8. A lossy rendering could parse as a
    /// record whose values differ from its bytes (issue 79), so such a
    /// file is doubt, never a record.
    fn text(&mut self, blob: Oid) -> Option<Rc<str>> {
        if let Some(text) = self.texts.get(&blob) {
            return text.clone();
        }
        let text = self
            .repo
            .find_blob(blob)
            .ok()
            .and_then(|object| std::str::from_utf8(object.content()).ok().map(Rc::from));
        self.texts.insert(blob, text.clone());
        text
    }

    /// The task file at `path` with `blob` and `text`, parsed once per run.
    fn read(&mut self, path: &str, blob: Oid, text: &str) -> Read {
        let key = (path.to_string(), blob);
        if let Some(read) = self.read.get(&key) {
            return read.clone();
        }
        let read = match RecordView::parse(RecordKind::Task, path, text) {
            Ok(record) => {
                let uid = super::acceptance::record_uid(&record.content).map(Rc::from);
                Read::Parsed(Rc::new(record), uid)
            }
            Err(_) => Read::Broken,
        };
        self.read.insert(key, read.clone());
        read
    }

    /// The records of the task the tree at `commit` holds, shared with the
    /// store's cache rather than copied.
    ///
    /// # Errors
    ///
    /// Returns a message when the commit or its tree cannot be read.
    pub(super) fn records_at(
        &mut self,
        commit: Oid,
        task: &Identity,
    ) -> Result<Vec<Rc<RecordView>>, String> {
        Ok(self
            .held_at(commit, task)?
            .records
            .into_iter()
            .map(|(_, record)| record)
            .collect())
    }

    /// Walk the history `push` reaches and `hide` does not, newest first:
    /// the first commit whose version shows a completion (the walk stops
    /// there), and why the walk proves no absence, when it does not.
    #[allow(clippy::too_many_lines)]
    fn walk(&mut self, task: &Identity, push: &[Oid], hide: &[Oid]) -> Walk {
        let mut found = Walk::default();
        if push.is_empty() {
            found.doubt = Some("no judged point to read".to_string());
            return found;
        }
        found.doubt.clone_from(&self.overlay);
        // Fast path: when `hide` is empty and no overlay is active, check the
        // single-pass `HistorySummary` for `push` before walking all commits.
        if hide.is_empty() && self.overlay.is_none() {
            let summary = self.history_summary(push);
            if !summary.has_anomaly {
                let id_present = summary.ids_seen.contains(task.id.as_str());
                let uid_present = task
                    .uid
                    .as_deref()
                    .is_some_and(|uid| summary.uids_seen.contains(uid));
                if !id_present && !uid_present {
                    return found;
                }
                // Present in history: prove clean absence of completions,
                // duplicates, and uid reuse from the task's own blobs/paths.
                let mut all_uids: BTreeSet<&str> = task.uid.as_deref().into_iter().collect();
                if let Some(seen) = summary.uids_by_id.get(task.id.as_str()) {
                    all_uids.extend(seen.iter().map(Rc::as_ref));
                }
                let mut all_paths: HashSet<&str> = HashSet::new();
                if let Some(paths) = summary.paths_by_id.get(task.id.as_str()) {
                    all_paths.extend(paths.iter().map(String::as_str));
                }
                if let Some(uid) = task.uid.as_deref() {
                    if let Some(paths) = summary.paths_by_uid.get(uid) {
                        all_paths.extend(paths.iter().map(String::as_str));
                    }
                }
                if all_uids.len() <= 1 && all_paths.len() <= 1 {
                    let sample_path = all_paths
                        .iter()
                        .next()
                        .copied()
                        .unwrap_or(task.own_file.as_str());
                    let mut candidate_blobs: Vec<Oid> = Vec::new();
                    if let Some(blobs) = summary.blobs_by_id.get(task.id.as_str()) {
                        candidate_blobs.extend(blobs.iter().copied());
                    }
                    if let Some(uid) = task.uid.as_deref() {
                        if let Some(blobs) = summary.blobs_by_uid.get(uid) {
                            for blob in blobs {
                                if !candidate_blobs.contains(blob) {
                                    candidate_blobs.push(*blob);
                                }
                            }
                        }
                    }
                    let any_completes = candidate_blobs
                        .iter()
                        .any(|blob| self.blob_shows_completion(*blob, sample_path));
                    if !any_completes {
                        return found;
                    }
                }
            }
        }
        let order = self.order(push, hide);
        let mut uids: BTreeSet<String> = task.uid.iter().cloned().collect();
        for &commit in &order.commits {
            if self.boundary.contains(&commit) {
                found.doubt.get_or_insert(format!(
                    "this clone is shallow at {commit}, so the history before it cannot be read; fetch it in full (`git fetch --unshallow`)"
                ));
            }
            let held = match self.held_at(commit, task) {
                Ok(held) => held,
                Err(reason) => {
                    found.doubt.get_or_insert(reason);
                    continue;
                }
            };
            if let Some(doubt) = held.doubt {
                found.doubt.get_or_insert(doubt);
            }
            uids.extend(held.uids);
            if let Some(doubt) = two_uids(task, &uids) {
                found.doubt.get_or_insert(doubt);
            }
            if held
                .records
                .iter()
                .any(|(_, record)| super::acceptance::shows_completion(record))
            {
                found.witness = Some(commit);
                return found;
            }
        }
        if let Some(reason) = &order.end {
            found.doubt.get_or_insert(reason.clone());
        }
        found
    }

    /// Judge the task against `judged` (the range anchor and the run's
    /// criteria bases outside the range), reading `outside` only to refuse.
    pub(super) fn judge(
        &mut self,
        task: &Identity,
        judged: &[Oid],
        outside: &Outside<'_>,
    ) -> TaskJudgement {
        self.judge_split(task, judged, judged, outside)
    }

    /// [`Self::judge`] with the criteria read at `criteria_points` only,
    /// a subset of `judged` (TSK-350 AC-6): every judged point still counts
    /// for whether a completion of the task landed.
    pub(super) fn judge_split(
        &mut self,
        task: &Identity,
        criteria_points: &[Oid],
        judged: &[Oid],
        outside: &Outside<'_>,
    ) -> TaskJudgement {
        if let Some(reason) = &self.overlay {
            return TaskJudgement::unreadable(reason.clone());
        }
        // The criteria at the judged points: the newest point's version.
        let mut points = Vec::new();
        for point in criteria_points {
            match self.held_at(*point, task) {
                Ok(held) => points.push((*point, held)),
                Err(reason) => return TaskJudgement::unreadable(reason),
            }
        }
        // An ancestry that cannot be read refuses (issue 79): read as "not
        // newer", it would let the points' agreement decide alone.
        let mut newest = None;
        for (point, held) in &points {
            let mut all = true;
            for (other, _) in &points {
                match super::acceptance::is_ancestor_or_same(self.repo, *other, *point) {
                    Ok(true) => {}
                    Ok(false) => {
                        all = false;
                        break;
                    }
                    Err(reason) => return TaskJudgement::unreadable(reason),
                }
            }
            if all {
                newest = Some((point, held));
                break;
            }
        }
        let mut diverged = false;
        let at_points = if let Some((_, held)) = newest {
            match (&held.doubt, held.records.first()) {
                (Some(doubt), _) => Err(doubt.clone()),
                (None, Some((_, record))) => Ok(Some(RecordView::clone(record))),
                (None, None) => Ok(None),
            }
        } else {
            match self.agreed(task, &points) {
                Ok(version) => Ok(version),
                Err(Disagreement::Unproved(reason)) => Err(reason),
                Err(Disagreement::Diverged(reason)) => {
                    diverged = true;
                    Err(reason)
                }
            }
        };
        let criteria = match at_points {
            Ok(Some(record)) => Authority::Held(Box::new(record)),
            Err(reason) => Authority::Unknown(reason),
            Ok(None) => match self.recovered(task, criteria_points) {
                Ok(Some(record)) => Authority::Held(Box::new(record)),
                Ok(None) => Authority::Absent,
                Err(reason) => Authority::Unknown(reason),
            },
        };
        let criteria_source = criteria_source(&points, &criteria, newest.is_none());
        let history = self.walk(task, judged, &[]);
        if let Some(witness) = history.witness {
            return TaskJudgement {
                landing: Landing::Landed { witness },
                criteria,
                criteria_source,
                diverged,
            };
        }
        let landing = match history.doubt {
            Some(doubt) => Landing::Unreadable(doubt),
            None => self.outside(task, judged, outside),
        };
        TaskJudgement {
            landing,
            criteria,
            criteria_source,
            diverged,
        }
    }

    /// The version the judged `points` agree on when none of them is newer
    /// than the others. A point that holds no record of the task and
    /// carries no doubt holds no version, so it neither agrees nor
    /// disagrees (issue 153): a default branch that never held a task
    /// planned on a diverged integration line leaves the line's version as
    /// the authority. Such a point still disagrees when its own history
    /// holds a version with other criteria, which it no longer holds.
    /// Held versions inherited unchanged from a point that replaced them
    /// do not compete. The remaining held criteria must agree.
    ///
    /// # Errors
    ///
    /// Returns why the criteria cannot be told: a point's doubt, held
    /// versions with different criteria, or an absent point whose history
    /// holds a version with other criteria or cannot prove which version
    /// it keeps ([`Self::recovered`]). Held versions that compete, and an
    /// absent point's earlier version with other criteria, are
    /// [`Disagreement::Diverged`] once the whole history of every holding
    /// point was read without doubt; every other reason is
    /// [`Disagreement::Unproved`]. Neither proves that a point decided
    /// nothing: the caller proves that ([`Self::inherits_criteria`]).
    fn agreed(
        &mut self,
        task: &Identity,
        points: &[(Oid, Held)],
    ) -> Result<Option<RecordView>, Disagreement> {
        let context = held_context(points);
        let unproved =
            |reason: String| Disagreement::Unproved(format!("{reason}; judged points: {context}"));
        let differ = || {
            format!("the judged points hold different versions of this task, and none of them is newer than the others: {context}")
        };
        let mut versions: Vec<(Oid, Oid, &RecordView)> = Vec::new();
        let mut absent: Vec<Oid> = Vec::new();
        for (point, held) in points {
            if let Some(doubt) = &held.doubt {
                return Err(unproved(doubt.clone()));
            }
            match held.records.first() {
                Some((blob, record)) => versions.push((*point, *blob, record.as_ref())),
                None => absent.push(*point),
            }
        }
        let Some((first, rest)) = versions.split_first() else {
            return Ok(None);
        };
        let signature = first.2.criteria.signature();
        if rest
            .iter()
            .any(|(_, _, record)| record.criteria.signature() != signature)
        {
            // Held versions compete by their criteria, so each introduction
            // is traced by criteria signature (SEC-306-01).
            let mut remaining = Vec::new();
            for &(point, blob, record) in &versions {
                let mut older = false;
                let held = Holding::new(point, blob, Version::criteria(record));
                for &(other, other_blob, version) in &versions {
                    let newer = Holding::new(other, other_blob, Version::criteria(version));
                    if held.version != newer.version
                        && self.yields(task, &held, &newer).map_err(unproved)?
                    {
                        older = true;
                        break;
                    }
                }
                if !older {
                    remaining.push((point, blob, record));
                }
            }
            versions = remaining;
        }
        let Some((_, _, first)) = versions.first() else {
            return Err(Disagreement::Unproved(differ()));
        };
        let signature = first.criteria.signature();
        if versions
            .iter()
            .any(|(_, _, record)| record.criteria.signature() != signature)
        {
            return Err(Disagreement::Diverged(differ()));
        }
        if !absent.is_empty() {
            if let Some(earlier) = self.recovered(task, &absent).map_err(unproved)? {
                if earlier.criteria.signature() != signature {
                    // `recovered` read only the absent points, so each
                    // holding point's whole history is read here too.
                    for (point, held) in points {
                        let Some((blob, record)) = held.records.first() else {
                            continue;
                        };
                        let holder = Holding::new(*point, *blob, Version::criteria(record));
                        self.introductions(task, holder.commit, &holder.version)
                            .map_err(|reason| unproved(holder.context(&reason)))?;
                    }
                    return Err(Disagreement::Diverged(differ()));
                }
            }
        }
        Ok(Some((*first).clone()))
    }

    /// The newest version of the task's record in the history of `judged`,
    /// for a task the judged points no longer hold: the newest version on
    /// every line of that history. A line's version is older than another
    /// line's only when that line inherited it unchanged: every commit that
    /// introduced it is a proper ancestor of every introduction of the other
    /// line's version. Lines that hold different versions otherwise give no answer.
    ///
    /// # Errors
    ///
    /// Returns the reason when the history cannot prove which version is
    /// the newest: an overlay, a shallow cut, an unreadable or ambiguous
    /// record, or lines that disagree.
    pub(super) fn recovered(
        &mut self,
        task: &Identity,
        judged: &[Oid],
    ) -> Result<Option<RecordView>, String> {
        if let Some(overlay) = &self.overlay {
            return Err(overlay.clone());
        }
        // Each walk hides the newest holders found so far with their
        // history, so the next holder it meets is on another line.
        let mut hidden: Vec<Oid> = Vec::new();
        let mut holders: Vec<(Oid, Oid, Rc<RecordView>)> = Vec::new();
        while let Some((commit, blob, record)) = self.first_holder(task, judged, &hidden)? {
            hidden.push(commit);
            holders.push((commit, blob, record));
        }
        // A holder's version is older when its line inherited it unchanged
        // from a line that holds another version. The rest must agree,
        // whatever order the walks met them in.
        // Lines here compete by criteria, status and epic ([`same_version`]).
        // Lines with other criteria are ordered by criteria introductions
        // alone, as held points are, so a status or epic change never erases
        // an earlier decision for competing criteria (SEC-306-04). Only
        // lines whose criteria agree are ordered by the whole tuple.
        let mut newest: Vec<usize> = Vec::new();
        for (index, (commit, blob, record)) in holders.iter().enumerate() {
            let mut older = false;
            for (other, other_blob, version) in &holders {
                if other == commit || same_version(record, version) {
                    continue;
                }
                let key = if record.criteria.signature() == version.criteria.signature() {
                    Version::standing
                } else {
                    Version::criteria
                };
                let held = Holding::new(*commit, *blob, key(record));
                let newer = Holding::new(*other, *other_blob, key(version));
                if self.yields(task, &held, &newer)? {
                    older = true;
                    break;
                }
            }
            if !older {
                newest.push(index);
            }
        }
        let Some(&first) = newest.first() else {
            return if holders.is_empty() {
                Ok(None)
            } else {
                Err("the target no longer holds this task, and each line of its history holds a version another line replaced, so which one it keeps cannot be told".to_string())
            };
        };
        let kept = &holders[first].2;
        if let Some(&other) = newest
            .iter()
            .find(|&&index| !same_version(kept, &holders[index].2))
        {
            return Err(format!(
                "the target no longer holds this task, and lines of its history hold different versions of it (one at {:.9}), so which one it keeps cannot be told",
                holders[other].0
            ));
        }
        Ok(Some(RecordView::clone(kept)))
    }

    /// Whether every introduction of `older`'s version precedes every
    /// introduction of `newer`'s. Comparing decisions, rather than tips,
    /// keeps a restored version competing even after its line merged the
    /// other version.
    fn yields(
        &mut self,
        task: &Identity,
        older: &Holding,
        newer: &Holding,
    ) -> Result<bool, String> {
        let earlier = self
            .introductions(task, older.commit, &older.version)
            .map_err(|reason| older.context(&reason))?;
        let later = self
            .introductions(task, newer.commit, &newer.version)
            .map_err(|reason| newer.context(&reason))?;
        for before in earlier {
            for &after in &later {
                if before == after
                    || !super::acceptance::is_ancestor_or_same(self.repo, before, after)?
                {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    /// Every introduction of `version` in the complete, unambiguous history
    /// of `holder`, walked once per holder and version in a run.
    fn introductions(
        &mut self,
        task: &Identity,
        holder: Oid,
        version: &Version,
    ) -> Result<Vec<Oid>, String> {
        let key = Traced {
            id: task.id.clone(),
            uid: task.uid.clone(),
            own_file: task.own_file.clone(),
            holder,
            version: version.clone(),
        };
        if let Some(found) = self.introduced.get(&key) {
            return found.clone();
        }
        let found = self.trace(task, holder, version);
        self.introduced.insert(key, found.clone());
        found
    }

    /// Walk `holder`'s history for the commits that introduce `version`: a
    /// commit holds it while some parent holds no record of the task or
    /// another version, or it has no parent. A merge that resolves the
    /// record to one parent's version against the other's therefore
    /// introduces the version it keeps, whatever its bytes; a version is
    /// what its caller compares, never the blob, so a resolution that keeps
    /// one side's criteria with new text still introduces them (SEC-306-01).
    fn trace(
        &mut self,
        task: &Identity,
        holder: Oid,
        version: &Version,
    ) -> Result<Vec<Oid>, String> {
        if let Some(overlay) = &self.overlay {
            return Err(overlay.clone());
        }
        let unreadable =
            |error: git2::Error| format!("cannot read the history: {}", error.message());
        let mut walk = history::revwalk(self.repo).map_err(unreadable)?;
        walk.push(holder).map_err(unreadable)?;
        let mut introduced = Vec::new();
        let mut uids: BTreeSet<String> = task.uid.iter().cloned().collect();
        // Whether each blob holds the version, read once per walk.
        let mut holds: HashMap<Oid, bool> = HashMap::new();
        for commit in walk {
            let commit = commit.map_err(unreadable)?;
            let held = self.history_at(task, commit, &mut uids)?;
            if !version.held(&held, &mut holds) {
                continue;
            }
            let parents = history::parents(
                self.repo,
                &self.repo.find_commit(commit).map_err(unreadable)?,
            )
            .map_err(unreadable)?;
            let mut decided = parents.is_empty();
            for parent in &parents {
                let held = self.history_at(task, *parent, &mut uids)?;
                if !version.held(&held, &mut holds) {
                    decided = true;
                    break;
                }
            }
            if decided {
                introduced.push(commit);
            }
        }
        if introduced.is_empty() {
            return Err("no introduction of this version could be proved".to_string());
        }
        Ok(introduced)
    }

    /// Whether `base` only inherits its criteria for the task (TSK-1605):
    /// `landed` holds the task, `base` holds the criteria its one merge base
    /// with `landed` holds, or neither of those two holds the task, and no
    /// commit that `base` reaches and `landed` does not decided them
    /// ([`Self::inherited`]). An amendment is a decision even when a later
    /// commit restored the earlier wording, so equal criteria at the two
    /// ends never prove this alone. This reads `landed`, the merge base, the
    /// commits outside `landed`'s history, their parents and the merge bases
    /// of merged parents; a judgement that `diverged` read all of
    /// `landed`'s history.
    ///
    /// # Errors
    ///
    /// Returns why inheritance cannot be proved: an overlay, a shallow cut,
    /// unreadable history or an ambiguous identity at any commit read.
    pub(super) fn inherits_criteria(
        &mut self,
        task: &Identity,
        base: Oid,
        landed: Oid,
    ) -> Result<bool, String> {
        if let Some(overlay) = &self.overlay {
            return Err(overlay.clone());
        }
        let unreadable =
            |error: git2::Error| format!("cannot read the history: {}", error.message());
        let shared = history::merge_bases(self.repo, base, landed).map_err(unreadable)?;
        let [shared] = shared.as_slice() else {
            return Ok(false);
        };
        let mut uids: BTreeSet<String> = task.uid.iter().cloned().collect();
        if self.criteria_at(task, landed, &mut uids)?.is_none() {
            return Ok(false);
        }
        let carried = self.criteria_at(task, *shared, &mut uids)?;
        if self.criteria_at(task, base, &mut uids)? != carried {
            return Ok(false);
        }
        let mut walk = history::revwalk(self.repo).map_err(unreadable)?;
        walk.push(base).map_err(unreadable)?;
        walk.hide(landed).map_err(unreadable)?;
        for commit in walk {
            let commit = commit.map_err(unreadable)?;
            if !self.inherited(task, commit, &mut uids)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Whether `commit` takes the task's criteria, or its absence, from its
    /// parents without deciding them. A commit that agrees with every
    /// parent inherits. A merge of two parents that differ inherits only
    /// the side that changed since their merge base, as an automatic merge
    /// does. Anything else is a decision: a direct change, an introduction,
    /// a removal, a resolution that keeps the unchanged side, and criteria
    /// neither parent holds.
    fn inherited(
        &mut self,
        task: &Identity,
        commit: Oid,
        uids: &mut BTreeSet<String>,
    ) -> Result<bool, String> {
        let unreadable =
            |error: git2::Error| format!("cannot read the history: {}", error.message());
        let own = self.criteria_at(task, commit, uids)?;
        let parents = history::parents(
            self.repo,
            &self.repo.find_commit(commit).map_err(unreadable)?,
        )
        .map_err(unreadable)?;
        if parents.is_empty() {
            return Ok(own.is_none());
        }
        let mut held = Vec::new();
        for parent in &parents {
            held.push(self.criteria_at(task, *parent, uids)?);
        }
        if held.iter().all(|version| *version == own) {
            return Ok(true);
        }
        let ([left, right], [ours, theirs]) = (parents.as_slice(), held.as_slice()) else {
            return Ok(false);
        };
        let mut forks = Vec::new();
        for fork in history::merge_bases(self.repo, *left, *right).map_err(unreadable)? {
            forks.push(self.criteria_at(task, fork, uids)?);
        }
        let Some((fork, rest)) = forks.split_first() else {
            return Ok(false);
        };
        if rest.iter().any(|other| other != fork) {
            return Ok(false);
        }
        Ok((ours == fork && own == *theirs) || (theirs == fork && own == *ours))
    }

    /// The task's criteria in the tree at `commit`, or `None` when that
    /// tree holds no record of the task.
    fn criteria_at(
        &mut self,
        task: &Identity,
        commit: Oid,
        uids: &mut BTreeSet<String>,
    ) -> Result<Option<Version>, String> {
        let held = self.history_at(task, commit, uids)?;
        Ok(held
            .records
            .first()
            .map(|(_, record)| Version::criteria(record)))
    }

    /// A historical tree must be readable before it can prove inheritance.
    fn history_at(
        &mut self,
        task: &Identity,
        commit: Oid,
        uids: &mut BTreeSet<String>,
    ) -> Result<Held, String> {
        if self.boundary.contains(&commit) {
            return Err(format!(
                "this clone is shallow at {commit}, so the history before it cannot be read; fetch it in full (`git fetch --unshallow`)"
            ));
        }
        let held = self.held_at(commit, task)?;
        if let Some(doubt) = &held.doubt {
            return Err(doubt.clone());
        }
        uids.extend(held.uids.iter().cloned());
        if let Some(doubt) = two_uids(task, uids) {
            return Err(doubt);
        }
        Ok(held)
    }

    /// The first commit, newest first, that `judged` reaches and `hide`
    /// does not and that holds a record of the task, with that record's
    /// blob and parsed record.
    fn first_holder(
        &mut self,
        task: &Identity,
        judged: &[Oid],
        hide: &[Oid],
    ) -> Result<Option<(Oid, Oid, Rc<RecordView>)>, String> {
        if hide.is_empty() && self.overlay.is_none() {
            let summary = self.history_summary(judged);
            if !summary.has_anomaly
                && !summary.ids_seen.contains(task.id.as_str())
                && task
                    .uid
                    .as_deref()
                    .is_none_or(|uid| !summary.uids_seen.contains(uid))
            {
                return Ok(None);
            }
        }
        let order = self.order(judged, hide);
        let mut uids: BTreeSet<String> = task.uid.iter().cloned().collect();
        for &commit in &order.commits {
            let held = self.history_at(task, commit, &mut uids)?;
            if let Some((blob, record)) = held.records.into_iter().next() {
                return Ok(Some((commit, blob, record)));
            }
        }
        if let Some(reason) = &order.end {
            return Err(reason.clone());
        }
        Ok(None)
    }

    /// The refs outside the judged points that make the answer unknown: a
    /// target tip that shows a completion, then a branch or remote-tracking
    /// ref that adds one; `Planned` when none does.
    fn outside(&mut self, task: &Identity, judged: &[Oid], outside: &Outside<'_>) -> Landing {
        for point in outside.own {
            match self.held_at(*point, task) {
                Ok(held) => {
                    if let Some(doubt) = held.doubt {
                        return Landing::Unreadable(doubt);
                    }
                }
                Err(reason) => return Landing::Unreadable(reason),
            }
        }
        for (reference, tip) in outside.tips {
            let held = match self.held_at(*tip, task) {
                Ok(held) => held,
                Err(reason) => return Landing::Unreadable(reason),
            };
            if let Some(doubt) = held.doubt {
                return Landing::Unreadable(doubt);
            }
            let reaches = match outside.at {
                Some(at) => match super::acceptance::is_ancestor_or_same(self.repo, at, *tip) {
                    Ok(reaches) => reaches,
                    Err(reason) => return Landing::Unreadable(reason),
                },
                None => false,
            };
            let shows = held
                .records
                .iter()
                .any(|(_, record)| super::acceptance::shows_completion(record));
            if (shows || reaches) && !held.records.is_empty() {
                return Landing::Unjudged {
                    reference: reference.clone(),
                    commit: *tip,
                };
            }
        }
        let tips: Vec<Oid> = outside.tips.iter().map(|(_, tip)| *tip).collect();
        if !tips.is_empty() {
            let history = self.walk(task, &tips, judged);
            if let Some(commit) = history.witness {
                let mut reference = commit.to_string();
                for (name, tip) in outside.tips {
                    match super::acceptance::is_ancestor_or_same(self.repo, commit, *tip) {
                        Ok(true) => {
                            reference.clone_from(name);
                            break;
                        }
                        Ok(false) => {}
                        Err(reason) => return Landing::Unreadable(reason),
                    }
                }
                return Landing::Unjudged { reference, commit };
            }
            if let Some(doubt) = history.doubt {
                return Landing::Unreadable(doubt);
            }
        }
        match self.holder_outside(task, outside.head, outside.replaced) {
            Ok(Some((holder, commit))) => Landing::Elsewhere { holder, commit },
            Ok(None) => Landing::Planned,
            Err(reason) => Landing::Unreadable(reason),
        }
    }

    /// A branch or remote-tracking ref that records a completion of the
    /// task outside the range ending at `head`: some commit it reaches and
    /// `head` does not adds the task's record, or changes it from every
    /// parent's version, to a version that shows a completion. A planned
    /// record held elsewhere is no landing (issue #67), and a copy inherited
    /// from the range's own commits (a branch stacked on this one, or this
    /// branch's remote copy with unrelated commits on top) adds nothing.
    ///
    /// # Errors
    ///
    /// Returns a message when the refs or their history cannot be read, so
    /// the caller fails closed.
    fn holder_outside(
        &mut self,
        task: &Identity,
        head: Oid,
        replaced: Option<&Replaced>,
    ) -> Result<Option<(String, Oid)>, String> {
        let unreadable =
            |error: git2::Error| format!("cannot read the branches of this clone: {error}");
        let outside = self.outside_index(head, replaced)?;
        let mut candidates: Vec<Oid> = Vec::new();
        if let Some(commits) = outside.by_id.get(task.id.as_str()) {
            candidates.extend(commits.iter().copied());
        }
        if let Some(uid) = task.uid.as_deref() {
            if let Some(commits) = outside.by_uid.get(uid) {
                for commit in commits {
                    if !candidates.contains(commit) {
                        candidates.push(*commit);
                    }
                }
            }
        }
        if candidates.is_empty() {
            return Ok(None);
        }
        if candidates.len() > 1 {
            candidates.sort_by_key(|oid| outside.order.get(oid).copied().unwrap_or(usize::MAX));
        }
        for commit in candidates {
            let found = self.held_at(commit, task)?;
            if found.records.is_empty() {
                continue;
            }
            let parents = history::parents(
                self.repo,
                &self.repo.find_commit(commit).map_err(unreadable)?,
            )
            .map_err(unreadable)?;
            let mut inherited = HashSet::new();
            for parent in parents {
                inherited.extend(
                    self.held_at(parent, task)?
                        .records
                        .into_iter()
                        .map(|(blob, _)| blob),
                );
            }
            let adds = found.records.iter().any(|(blob, record)| {
                !inherited.contains(blob) && super::acceptance::shows_completion(record)
            });
            if !adds {
                continue;
            }
            let mut holder = commit.to_string();
            for (_, short, tip) in &outside.refs {
                if super::acceptance::is_ancestor_or_same(self.repo, commit, *tip)? {
                    holder.clone_from(short);
                    break;
                }
            }
            return Ok(Some((holder, commit)));
        }
        Ok(None)
    }
}

enum TaskRelPath {
    NotTask,
    NonUtf8Epic,
    Task(String),
}

/// Classify a path relative to `project-management/` using the exact same rules
/// as `acceptance::task_entries_in`.
fn task_path_from_pm_rel(rel_bytes: &[u8]) -> TaskRelPath {
    let parts: Vec<&[u8]> = rel_bytes.split(|byte| *byte == b'/').collect();
    match parts.as_slice() {
        [b"tasks", file] => {
            let file_name = crate::git::GitName::from_bytes(file);
            let Ok(name) = file_name.rule_text() else {
                return TaskRelPath::NotTask;
            };
            let full = format!("project-management/tasks/{name}");
            if super::work_start::record_kind_for_tree_path(&full) == Some(RecordKind::Task) {
                TaskRelPath::Task(full)
            } else {
                TaskRelPath::NotTask
            }
        }
        [b"epics", epic, b"tasks", file] => {
            let file_name = crate::git::GitName::from_bytes(file);
            let Ok(name) = file_name.rule_text() else {
                return TaskRelPath::NotTask;
            };
            let candidate = format!("project-management/tasks/{name}");
            if super::work_start::record_kind_for_tree_path(&candidate) != Some(RecordKind::Task) {
                return TaskRelPath::NotTask;
            }
            let epic_name = crate::git::GitName::from_bytes(epic);
            let Ok(epic_text) = epic_name.rule_text() else {
                return TaskRelPath::NonUtf8Epic;
            };
            TaskRelPath::Task(format!("project-management/epics/{epic_text}/tasks/{name}"))
        }
        _ => TaskRelPath::NotTask,
    }
}

/// Whether a task file may name `task`, whether it parses or not: its
/// text holds the task's id or uid, or the text the frontmatter parser
/// reads as YAML holds a backslash, with which a double-quoted value can
/// spell either by escapes. YAML has no other way to build a string from
/// text that does not hold it, so a file with none of these is another
/// task's (TSK-234 review rounds 6 and 7). That holds for a supported id
/// and a canonical uid, which are strings; a uid in any other form may be
/// a boolean or number another spelling also reads as (`TRUE` and `true`),
/// so every file may name a task that carries one (round 13).
fn may_spell(content: &str, task: &Identity) -> bool {
    if task
        .uid
        .as_deref()
        .is_some_and(|uid| !crate::ids::is_uid(uid))
    {
        return true;
    }
    let literal = content.contains(task.id.as_str())
        || task.uid.as_deref().is_some_and(|uid| content.contains(uid));
    literal || crate::validate::frontmatter_scope(content).contains('\\')
}

/// Describe the versions read at the fixed points, including missing or
/// ambiguous records, without substituting a landing witness for authority.
fn held_context(points: &[(Oid, Held)]) -> String {
    points
        .iter()
        .map(|(point, held)| {
            if held.records.is_empty() {
                format!(
                    "{point:.9} holds {}",
                    if held.doubt.is_some() {
                        "an unreadable version"
                    } else {
                        "no record"
                    }
                )
            } else {
                let blobs = held
                    .records
                    .iter()
                    .map(|(blob, _)| format!("{blob:.9}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("{point:.9} holds {blobs}")
            }
        })
        .collect::<Vec<_>>()
        .join("; ")
}

fn criteria_source(points: &[(Oid, Held)], authority: &Authority, unordered: bool) -> String {
    let Authority::Held(kept) = authority else {
        let state = if matches!(authority, Authority::Absent) {
            "absent"
        } else {
            "unknown"
        };
        return format!(
            "criteria authority {state}; judged points: {}",
            held_context(points)
        );
    };
    for (point, held) in points {
        if let Some((blob, _)) = held
            .records
            .iter()
            .find(|(_, record)| record.content == kept.content)
        {
            let mut source = format!("criteria authority: {point:.9} holds {blob:.9}");
            if unordered {
                for (other, version) in points {
                    if let Some((old_blob, old)) = version.records.first() {
                        if old.criteria.signature() != kept.criteria.signature() {
                            let _ =
                                write!(source, "; {other:.9} holds older version {old_blob:.9}");
                        }
                    }
                }
            }
            return source;
        }
    }
    format!(
        "criteria authority recovered from the judged history; judged points: {}",
        held_context(points)
    )
}

/// What makes two records of a task one version for a caller: the criteria
/// signature the freeze compares, for the versions judged points hold
/// (`agreed`) and for lines of a history the points no longer hold whose
/// criteria differ (`recovered`); and with it the status and epic
/// ([`same_version`]) only for such lines whose criteria agree.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Version {
    criteria: Vec<super::record_text::CriterionKey>,
    standing: Option<(String, Option<String>)>,
}

impl Version {
    /// The version `record` holds, by its criteria alone.
    fn criteria(record: &RecordView) -> Self {
        Self {
            criteria: record.criteria.signature(),
            standing: None,
        }
    }

    /// The version `record` holds, by its criteria, status and epic.
    fn standing(record: &RecordView) -> Self {
        Self {
            criteria: record.criteria.signature(),
            standing: Some((record.status.clone(), record.epic_id.clone())),
        }
    }

    /// Whether `record` is this version.
    fn is(&self, record: &RecordView) -> bool {
        record.criteria.signature() == self.criteria
            && self
                .standing
                .as_ref()
                .is_none_or(|(status, epic)| *status == record.status && *epic == record.epic_id)
    }

    /// Whether `held` holds this version, reading each blob once through
    /// `seen`.
    fn held(&self, held: &Held, seen: &mut HashMap<Oid, bool>) -> bool {
        held.records
            .iter()
            .any(|(blob, record)| *seen.entry(*blob).or_insert_with(|| self.is(record)))
    }
}

/// What one walk of [`RecordStore::trace`] answers for: one task, by its
/// whole identity, one holder and one version.
#[derive(PartialEq, Eq, Hash)]
struct Traced {
    id: String,
    uid: Option<String>,
    own_file: String,
    holder: Oid,
    version: Version,
}

/// A version held at a commit, with the blob that names it in messages.
struct Holding {
    commit: Oid,
    blob: Oid,
    version: Version,
}

impl Holding {
    fn new(commit: Oid, blob: Oid, version: Version) -> Self {
        Self {
            commit,
            blob,
            version,
        }
    }

    /// `reason`, prefixed with the history it was read in.
    fn context(&self, reason: &str) -> String {
        format!(
            "reading the history of {:.9} ({:.9}): {reason}",
            self.commit, self.blob
        )
    }
}

/// Whether two versions of a task's record keep the same authority: the
/// same criteria, status and epic.
fn same_version(one: &RecordView, other: &RecordView) -> bool {
    one.criteria.signature() == other.criteria.signature()
        && one.status == other.status
        && one.epic_id == other.epic_id
}

/// Why the uids `seen` with the task's id make its identity ambiguous:
/// one id carried with two uids is reuse, so no version can be told to be
/// this task's. Successive versions and records without a uid are one task.
fn two_uids(task: &Identity, seen: &BTreeSet<String>) -> Option<String> {
    (seen.len() > 1).then(|| {
        let uids: Vec<&str> = seen.iter().map(String::as_str).collect();
        format!(
            "the history carries the id {} with another uid ({}), so which task each version is cannot be told",
            task.id,
            uids.join(" and ")
        )
    })
}

/// What a walk of one task's history found ([`RecordStore::walk`]).
#[derive(Default)]
struct Walk {
    /// The first commit, newest first, whose version shows a completion.
    witness: Option<Oid>,
    /// Why the walk proves no absence, when it does not.
    doubt: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(root: &std::path::Path, args: &[&str]) -> String {
        let out = crate::git::command()
            .args(args)
            .current_dir(root)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn record(uid: &str) -> String {
        format!("---\nid: TSK-001\nuid: {uid}\nstatus: todo\nintegration_target: main\n---\n\n# Work\n\n## Acceptance Criteria\n\n- AC-1 When run, the system shall work.\n\n## Closeout\n\nPending.\n")
    }

    /// A repository whose `main` holds a planned TSK-001 written with
    /// `first`, then rewritten with `second` uid, then two more commits.
    fn history(first: &str, second: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q", "-b", "main"]);
        git(root, &["config", "user.email", "t@example.com"]);
        git(root, &["config", "user.name", "t"]);
        let path = root.join("project-management/tasks/TSK-001.md");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        for (step, text) in [record(first), record(second), String::new(), String::new()]
            .into_iter()
            .enumerate()
        {
            if text.is_empty() {
                std::fs::write(root.join(format!("note-{step}.txt")), "note\n").unwrap();
            } else {
                std::fs::write(&path, text).unwrap();
            }
            git(root, &["add", "-A"]);
            git(
                root,
                &[
                    "commit",
                    "-q",
                    "--allow-empty",
                    "-m",
                    &format!("step {step}"),
                ],
            );
        }
        dir
    }

    fn judge(root: &std::path::Path, uid: &str) -> TaskJudgement {
        let repo = Repository::open(root).unwrap();
        let head = repo.head().unwrap().peel_to_commit().unwrap().id();
        let identity = Identity::named("TSK-001", Some(uid.to_string()), "TSK-001.md");
        RecordStore::new(&repo).judge(
            &identity,
            &[head],
            &Outside {
                head,
                tips: &[],
                at: None,
                own: &[],
                replaced: None,
            },
        )
    }

    /// What the store reads of TSK-001 in the tree of `head`.
    fn held(repo: &Repository, head: Oid) -> Result<Held, String> {
        RecordStore::new(repo).held_at(head, &Identity::named("TSK-001", None, "TSK-001.md"))
    }

    /// Item 2189: every tree that holds the same record blob shares one
    /// parsed record, a changed blob gets its own, and a tree's task entries
    /// are listed once and shared, so memory does not grow with the number
    /// of commits a judgement walks.
    #[test]
    fn trees_holding_one_blob_share_one_parsed_record_and_entries() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q", "-b", "main"]);
        git(root, &["config", "user.email", "t@example.com"]);
        git(root, &["config", "user.name", "t"]);
        let task = root.join("project-management/tasks/TSK-001.md");
        let note = root.join("project-management/notes.md");
        std::fs::create_dir_all(task.parent().unwrap()).unwrap();
        let first = "7d1a4b2c-0000-4000-8000-000000000001";
        let second = "7d1a4b2c-0000-4000-8000-000000000002";
        let mut commits = Vec::new();
        // The second commit changes only another file under
        // `project-management`, so its tree differs while TSK-001's blob
        // stays the same; the third rewrites TSK-001.
        for (step, (uid, other)) in [(first, "one"), (first, "two"), (second, "two")]
            .into_iter()
            .enumerate()
        {
            std::fs::write(&task, record(uid)).unwrap();
            std::fs::write(&note, other).unwrap();
            git(root, &["add", "-A"]);
            git(root, &["commit", "-q", "-m", &format!("step {step}")]);
            commits.push(git(root, &["rev-parse", "HEAD"]).parse::<Oid>().unwrap());
        }
        let repo = Repository::open(root).unwrap();
        let identity = Identity::named("TSK-001", None, "TSK-001.md");
        let mut store = RecordStore::new(&repo);
        let held: Vec<Held> = commits
            .iter()
            .map(|commit| store.held_at(*commit, &identity).unwrap())
            .collect();
        let [one, two, three] = held.as_slice() else {
            panic!("three commits");
        };
        let (blob_one, record_one) = &one.records[0];
        let (blob_two, record_two) = &two.records[0];
        let (blob_three, record_three) = &three.records[0];
        assert_eq!(blob_one, blob_two);
        assert_ne!(blob_two, blob_three);
        assert!(Rc::ptr_eq(record_one, record_two), "one blob, one parse");
        assert!(
            !Rc::ptr_eq(record_two, record_three),
            "a new blob parses anew"
        );
        // The store's parse cache, both trees' cached holdings and the two
        // returned holdings all point at one record: nothing deep-copied it.
        assert_eq!(Rc::strong_count(record_one), 5);
        // A repeated lookup shares the cached record too.
        let again = store.held_at(commits[0], &identity).unwrap();
        assert!(Rc::ptr_eq(&again.records[0].1, record_one));

        let tree_of = |commit: Oid| {
            repo.find_commit(commit)
                .unwrap()
                .tree()
                .unwrap()
                .get_name("project-management")
                .unwrap()
                .id()
        };
        let (tree_one, tree_two) = (tree_of(commits[0]), tree_of(commits[1]));
        assert_ne!(tree_one, tree_two);
        let entries = store.entries_of(commits[0], tree_one).unwrap();
        let shared = store.entries_of(commits[0], tree_one).unwrap();
        assert!(Rc::ptr_eq(&entries, &shared), "entries are listed once");
        let other = store.entries_of(commits[1], tree_two).unwrap();
        assert!(!Rc::ptr_eq(&entries, &other));
        assert_eq!(entries.len(), other.len());
    }

    fn remove_object(repo: &Repository, oid: Oid) {
        let hex = oid.to_string();
        std::fs::remove_file(repo.path().join("objects").join(&hex[..2]).join(&hex[2..])).unwrap();
    }

    /// Issue 79: a task file that does not parse may be this task, and a
    /// file that is not UTF-8 is never parsed from a lossy rendering.
    #[test]
    fn r22_a_malformed_or_undecodable_task_file_is_doubt() {
        for (name, text) in [
            (
                b"project-management/tasks/TSK-999.md".as_slice(),
                b"---\nid: TSK-001\nstatus: [unclosed\n---\n".as_slice(),
            ),
            (
                b"project-management/tasks/TSK-001.md".as_slice(),
                b"---\nid: TSK-001\nstatus: todo\nintegration_target: caf\xff\n---\n".as_slice(),
            ),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let (repo, head) = crate::git::repo_with_tree(dir.path(), &[(name, text)]);
            let found = held(&repo, head).unwrap();
            assert!(found.doubt.is_some(), "{}", String::from_utf8_lossy(name));
            assert!(found.records.is_empty());
        }
    }

    /// Issue 79: a tree a task directory names that cannot be read, and an
    /// epic directory whose name is not UTF-8, refuse instead of reading
    /// as no record.
    #[test]
    fn r22_unreadable_task_directories_refuse() {
        for path in [
            "project-management",
            "project-management/tasks",
            "project-management/epics",
            "project-management/epics/EPC-001",
            "project-management/epics/EPC-001/tasks",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let (repo, head) = crate::git::repo_with_tree(
                dir.path(),
                &[
                    (
                        b"project-management/tasks/TSK-001.md",
                        b"---\nid: TSK-001\nstatus: todo\n---\n",
                    ),
                    (
                        b"project-management/epics/EPC-001/tasks/TSK-002.md",
                        b"---\nid: TSK-002\nstatus: todo\n---\n",
                    ),
                ],
            );
            let tree = repo
                .find_commit(head)
                .unwrap()
                .tree()
                .unwrap()
                .get_path(std::path::Path::new(path))
                .unwrap()
                .id();
            remove_object(&repo, tree);
            drop(repo);
            let repo = Repository::open(dir.path()).unwrap();
            assert!(held(&repo, head).is_err(), "{path}");
        }
        let dir = tempfile::tempdir().unwrap();
        let (repo, head) = crate::git::repo_with_tree(
            dir.path(),
            &[(
                b"project-management/epics/EPC-001\xff/tasks/TSK-001.md",
                b"---\nid: TSK-001\nstatus: todo\n---\n",
            )],
        );
        assert!(held(&repo, head).is_err());
    }

    /// The control: absent directories, an entry of another kind, a file
    /// that is no task record and another task's record hold nothing.
    #[test]
    fn r22_absent_directories_and_other_tasks_hold_nothing() {
        for files in [
            vec![],
            vec![(
                b"project-management".as_slice(),
                b"ordinary file".as_slice(),
            )],
            vec![(
                b"project-management/epics/EPC-001\xff/tasks/note.md".as_slice(),
                b"not a task record".as_slice(),
            )],
            vec![(
                b"project-management/tasks/TSK-002.md".as_slice(),
                b"---\nid: TSK-002\nstatus: todo\n---\n".as_slice(),
            )],
        ] {
            let dir = tempfile::tempdir().unwrap();
            let (repo, head) = crate::git::repo_with_tree(dir.path(), &files);
            let found = held(&repo, head).unwrap();
            assert!(found.records.is_empty() && found.doubt.is_none());
        }
    }

    /// Issue 79: a branch that cannot be peeled to a commit refuses the
    /// search for a holder outside the range instead of being skipped.
    #[test]
    fn r22_holder_refuses_unpeelable_branch() {
        let dir = tempfile::tempdir().unwrap();
        let (repo, head) = crate::git::repo_with_tree(dir.path(), &[]);
        let task = Identity::named("TSK-001", None, "TSK-001.md");
        let blob = repo.blob(b"not a commit").unwrap();
        std::fs::write(repo.path().join("refs/heads/broken"), format!("{blob}\n")).unwrap();
        assert!(RecordStore::new(&repo)
            .holder_outside(&task, head, None)
            .is_err());
        std::fs::remove_file(repo.path().join("refs/heads/broken")).unwrap();
        assert!(RecordStore::new(&repo)
            .holder_outside(&task, head, None)
            .unwrap()
            .is_none());
    }

    const UID: &str = "6f1c2b8e-3d4a-4f5b-9c6d-7e8f9a0b1c2d";
    const OTHER: &str = "0a1b2c3d-4e5f-4a6b-8c7d-9e0f1a2b3c4d";

    /// A complete history with one identity proves a planned task.
    #[test]
    fn a_complete_history_proves_a_planned_task() {
        let dir = history(UID, UID);
        let judgement = judge(dir.path(), UID);
        assert!(matches!(judgement.landing, Landing::Planned));
        assert!(matches!(judgement.criteria, Authority::Held(_)));
    }

    /// A shallow clone cuts the history, so it never proves a task planned
    /// (TSK-234 design D2, proof of absence).
    #[test]
    fn a_shallow_clone_gives_no_planned_answer() {
        let dir = history(UID, UID);
        let clone = tempfile::tempdir().unwrap();
        let url = format!("file://{}", dir.path().display());
        codeflow_fixture::clone(clone.path(), &url, "copy")
            .depth(2)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .run();
        let judgement = judge(&clone.path().join("copy"), UID);
        match judgement.landing {
            Landing::Unreadable(reason) => assert!(reason.contains("shallow"), "{reason}"),
            _ => panic!("a shallow clone proved an answer"),
        }
    }

    /// One id carried with two uids in the judged history is ambiguous
    /// reuse: the landing is unknown, never planned (TSK-234 design D2).
    #[test]
    fn one_id_with_two_uids_gives_no_planned_answer() {
        let dir = history(OTHER, UID);
        let judgement = judge(dir.path(), UID);
        match judgement.landing {
            Landing::Unreadable(reason) => assert!(reason.contains("another uid"), "{reason}"),
            _ => panic!("an ambiguous identity proved an answer"),
        }
    }

    /// A line forked before the target completed and deleted the task, and
    /// merged after, still holds the older planned version. That version is
    /// older on the target's own line, so the completed version is the
    /// authority (TSK-234 review round 5).
    #[test]
    fn a_stale_line_does_not_compete_with_the_newest_version() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q", "-b", "main"]);
        git(root, &["config", "user.email", "t@example.com"]);
        git(root, &["config", "user.name", "t"]);
        let path = root.join("project-management/tasks/TSK-001.md");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, record(UID)).unwrap();
        git(root, &["add", "-A"]);
        git(root, &["commit", "-q", "-m", "plan"]);
        git(root, &["switch", "-q", "-c", "stale"]);
        std::fs::write(root.join("note.txt"), "note\n").unwrap();
        git(root, &["add", "-A"]);
        git(root, &["commit", "-q", "-m", "stale work"]);
        git(root, &["switch", "-q", "main"]);
        std::fs::write(
            &path,
            record(UID).replace("status: todo", "status: complete"),
        )
        .unwrap();
        git(root, &["add", "-A"]);
        git(root, &["commit", "-q", "-m", "complete"]);
        std::fs::remove_file(&path).unwrap();
        git(root, &["add", "-A"]);
        git(root, &["commit", "-q", "-m", "delete"]);
        git(root, &["merge", "-q", "--no-ff", "--no-edit", "stale"]);
        assert!(!path.exists(), "the merge keeps the deletion");
        let judgement = judge(root, UID);
        assert!(matches!(judgement.landing, Landing::Landed { .. }));
        match judgement.criteria {
            Authority::Held(record) => assert_eq!(record.status, "complete"),
            Authority::Absent => panic!("absent"),
            Authority::Unknown(reason) => panic!("unknown: {reason}"),
        }
    }

    const LINE: &str = "integration/EPC-001-line";
    const RECORD: &str = "project-management/tasks/TSK-001.md";

    /// One commit's change to a fixture tree.
    enum Step {
        /// A commit that changes no record.
        Note,
        /// Write `text` at `path`.
        File(&'static str, String),
        /// Delete the task's record.
        Delete,
    }

    /// A repository whose `main` commits `base`, then forks [`LINE`]; each
    /// branch then commits its own steps, so neither tip is an ancestor of
    /// the other, as when a line has diverged from `main`.
    fn diverged(base: Step, main: Vec<Step>, line: Vec<Step>) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q", "-b", "main"]);
        git(root, &["config", "user.email", "t@example.com"]);
        git(root, &["config", "user.name", "t"]);
        let mut count = 0;
        let mut apply = |step: Step| {
            count += 1;
            match step {
                Step::Note => {
                    std::fs::write(root.join(format!("note-{count}.txt")), "note\n").unwrap();
                }
                Step::File(path, text) => {
                    let path = root.join(path);
                    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                    std::fs::write(path, text).unwrap();
                }
                Step::Delete => std::fs::remove_file(root.join(RECORD)).unwrap(),
            }
            git(root, &["add", "-A"]);
            git(root, &["commit", "-q", "-m", &format!("step {count}")]);
        };
        apply(base);
        git(root, &["branch", LINE]);
        for step in main {
            apply(step);
        }
        git(root, &["switch", "-q", LINE]);
        for step in line {
            apply(step);
        }
        dir
    }

    /// Judge TSK-001 at the tips `points` name, in that order, as the
    /// pre-push does with the line's tip as the range anchor and `main`'s
    /// tip as the candidate authority.
    fn judge_at(root: &std::path::Path, points: &[&str]) -> TaskJudgement {
        let repo = Repository::open(root).unwrap();
        let judged: Vec<Oid> = points
            .iter()
            .map(|name| {
                repo.revparse_single(name)
                    .unwrap()
                    .peel_to_commit()
                    .unwrap()
                    .id()
            })
            .collect();
        let identity = Identity::named("TSK-001", Some(UID.to_string()), "TSK-001.md");
        RecordStore::new(&repo).judge(
            &identity,
            &judged,
            &Outside {
                head: judged[0],
                tips: &[],
                at: None,
                own: &[],
                replaced: None,
            },
        )
    }

    /// TSK-001's record with its one criterion reading `criterion`.
    fn with_criterion(criterion: &str) -> String {
        record(UID).replace("When run, the system shall work.", criterion)
    }

    /// Issue 153: a line that has diverged from `main` holds a task `main`
    /// never held. `main` holds no version, so the line's version is the
    /// authority, in either order of the judged points.
    #[test]
    fn a_point_that_never_held_the_task_holds_no_version() {
        let dir = diverged(
            Step::Note,
            vec![Step::Note],
            vec![Step::File(RECORD, record(UID))],
        );
        for points in [[LINE, "main"], ["main", LINE]] {
            let judgement = judge_at(dir.path(), &points);
            assert!(matches!(judgement.landing, Landing::Planned), "{points:?}");
            match judgement.criteria {
                Authority::Held(held) => assert_eq!(
                    held.criteria.signature(),
                    RecordView::parse(RecordKind::Task, RECORD, &record(UID))
                        .unwrap()
                        .criteria
                        .signature(),
                    "{points:?}"
                ),
                Authority::Absent => panic!("{points:?}: absent"),
                Authority::Unknown(reason) => panic!("{points:?}: unknown: {reason}"),
            }
        }
    }

    /// Issue 176: main inherited v1, and the diverged line replaced it.
    /// This was the refusing shape before held inheritance was considered.
    #[test]
    fn a_version_the_line_replaced_does_not_compete() {
        let newer = with_criterion("When run, the system shall work fast.");
        let dir = diverged(
            Step::File(RECORD, record(UID)),
            vec![Step::Note],
            vec![Step::File(RECORD, newer.clone())],
        );
        let signature = RecordView::parse(RecordKind::Task, RECORD, &newer)
            .unwrap()
            .criteria
            .signature();
        for points in [[LINE, "main"], ["main", LINE]] {
            match judge_at(dir.path(), &points).criteria {
                Authority::Held(held) => assert_eq!(held.criteria.signature(), signature),
                Authority::Unknown(reason) => panic!("{points:?}: {reason}"),
                Authority::Absent => panic!("{points:?}: absent"),
            }
        }
    }

    /// Concurrent amendments still compete. The unchanged-main shape now
    /// belongs to `a_version_the_line_replaced_does_not_compete`.
    #[test]
    fn held_versions_that_differ_still_give_no_answer() {
        let dir = diverged(
            Step::File(RECORD, record(UID)),
            vec![Step::File(
                RECORD,
                with_criterion("When run, the system shall stop."),
            )],
            vec![Step::File(
                RECORD,
                with_criterion("When run, the system shall work fast."),
            )],
        );
        for points in [[LINE, "main"], ["main", LINE]] {
            match judge_at(dir.path(), &points).criteria {
                Authority::Unknown(reason) => {
                    assert!(reason.contains("different versions"), "{reason}");
                }
                _ => panic!("two different held versions gave an answer"),
            }
        }
    }

    fn positive_shape() -> tempfile::TempDir {
        diverged(
            Step::File(RECORD, record(UID)),
            vec![Step::Note],
            vec![Step::File(
                RECORD,
                with_criterion("When run, the system shall work fast."),
            )],
        )
    }

    fn refuses_both_orders(root: &std::path::Path, reason: &str) {
        for points in [[LINE, "main"], ["main", LINE]] {
            match judge_at(root, &points).criteria {
                Authority::Unknown(why) => assert!(why.contains(reason), "{points:?}: {why}"),
                _ => panic!("{points:?}: uncertain history selected authority"),
            }
        }
    }

    fn save(root: &std::path::Path, path: &str, text: &str) {
        std::fs::write(root.join(path), text).unwrap();
        git(root, &["add", "-A"]);
        git(root, &["commit", "-q", "-m", "fixture change"]);
    }

    /// `text` with a new description line and the same criteria.
    fn reworded(text: &str) -> String {
        text.replace("# Work\n", "# Work\n\nReworded after a merge.\n")
    }

    /// Merge the amended line into main, then deliberately choose v1's
    /// criteria, written as `v1`. Advancing the line afterwards keeps the
    /// judged tips unordered.
    fn main_chooses_old_version(in_merge: bool, v1: &str) -> tempfile::TempDir {
        let dir = positive_shape();
        let root = dir.path();
        git(root, &["switch", "main"]);
        if in_merge {
            git(root, &["merge", "--no-ff", "--no-commit", LINE]);
            save(root, RECORD, v1);
        } else {
            git(root, &["merge", "--no-ff", "-m", "take v2", LINE]);
            save(root, RECORD, v1);
        }
        git(root, &["switch", LINE]);
        save(root, "later.txt", "the line advanced\n");
        let repo = Repository::open(root).unwrap();
        let main = repo.revparse_single("main").unwrap().id();
        let line = repo.revparse_single(LINE).unwrap().id();
        assert!(!repo.graph_descendant_of(main, line).unwrap());
        assert!(!repo.graph_descendant_of(line, main).unwrap());
        dir
    }

    #[test]
    fn a_revert_to_the_inherited_bytes_still_competes() {
        let dir = main_chooses_old_version(false, &record(UID));
        refuses_both_orders(dir.path(), "different versions");
    }

    #[test]
    fn a_merge_resolution_to_the_inherited_bytes_still_competes() {
        let dir = main_chooses_old_version(true, &record(UID));
        refuses_both_orders(dir.path(), "different versions");
    }

    /// SEC-306-01: a revert to v1's criteria with new text is still a
    /// decision for v1, so main does not inherit the line's v2 by bytes.
    #[test]
    fn a_revert_to_the_inherited_criteria_with_new_text_still_competes() {
        let dir = main_chooses_old_version(false, &reworded(&record(UID)));
        refuses_both_orders(dir.path(), "different versions");
    }

    /// SEC-306-01: the same for a merge resolution on main.
    #[test]
    fn a_merge_resolution_to_the_inherited_criteria_with_new_text_still_competes() {
        let dir = main_chooses_old_version(true, &reworded(&record(UID)));
        refuses_both_orders(dir.path(), "different versions");
    }

    #[test]
    fn a_fresh_main_version_replaces_the_lines_inherited_version() {
        let dir = positive_shape();
        let root = dir.path();
        git(root, &["switch", "main"]);
        git(root, &["merge", "--no-ff", "-m", "take v2", LINE]);
        save(
            root,
            RECORD,
            &with_criterion("When run, the system shall work safely."),
        );
        git(root, &["switch", LINE]);
        save(root, "later.txt", "the line advanced\n");
        for points in [[LINE, "main"], ["main", LINE]] {
            let Authority::Held(held) = judge_at(root, &points).criteria else {
                panic!("{points:?}: inherited v2 competed with fresh v3");
            };
            assert!(held.content.contains("work safely"));
        }
    }

    #[test]
    fn a_merge_resolution_on_the_line_still_competes() {
        let dir = line_resolves_concurrent_amendments(&with_criterion(
            "When run, the system shall work fast.",
        ));
        refuses_both_orders(dir.path(), "different versions");
    }

    /// SEC-306-01: a line that resolves a conflict with main's concurrent
    /// amendment to its own criteria, with new text, keeps its earlier
    /// decision, so main's amendment still competes in both point orders.
    #[test]
    fn a_merge_resolution_on_the_line_with_new_text_still_competes() {
        let dir = line_resolves_concurrent_amendments(&reworded(&with_criterion(
            "When run, the system shall work fast.",
        )));
        refuses_both_orders(dir.path(), "different versions");
    }

    /// Main and the line amend the criteria concurrently; the line merges
    /// main, resolving the record's conflict to `resolved`; main then
    /// advances so the tips stay unordered.
    fn line_resolves_concurrent_amendments(resolved: &str) -> tempfile::TempDir {
        let dir = diverged(
            Step::File(RECORD, record(UID)),
            vec![Step::File(
                RECORD,
                with_criterion("When run, the system shall stop."),
            )],
            vec![Step::File(
                RECORD,
                with_criterion("When run, the system shall work fast."),
            )],
        );
        let root = dir.path();
        let merge = crate::git::command()
            .args(["merge", "--no-ff", "--no-commit", "main"])
            .current_dir(root)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .output()
            .unwrap();
        assert!(!merge.status.success(), "the record must conflict");
        assert!(Repository::open(root)
            .unwrap()
            .path()
            .join("MERGE_HEAD")
            .exists());
        save(root, RECORD, resolved);
        git(root, &["switch", "main"]);
        save(root, "later.txt", "main advanced\n");
        dir
    }

    #[test]
    fn an_independent_reintroduction_of_the_same_bytes_still_competes() {
        let dir = diverged(
            Step::File(RECORD, record(UID)),
            vec![Step::Delete, Step::File(RECORD, record(UID))],
            vec![Step::File(
                RECORD,
                with_criterion("When run, the system shall work fast."),
            )],
        );
        refuses_both_orders(dir.path(), "different versions");
    }

    /// Introductions are traced by criteria signature (SEC-306-01), so an
    /// edit on main that keeps v1's criteria decides nothing about them:
    /// main still holds the criteria the line replaced.
    #[test]
    fn a_noncriteria_record_edit_on_main_does_not_compete() {
        let dir = diverged(
            Step::File(RECORD, record(UID)),
            vec![Step::File(
                RECORD,
                format!("{}\nA main-side note.\n", record(UID)),
            )],
            vec![Step::File(
                RECORD,
                with_criterion("When run, the system shall work fast."),
            )],
        );
        for points in [[LINE, "main"], ["main", LINE]] {
            let Authority::Held(held) = judge_at(dir.path(), &points).criteria else {
                panic!("{points:?}: a text edit on main competed with the line's criteria");
            };
            assert!(held.content.contains("work fast"), "{points:?}");
        }
    }

    #[test]
    fn shallow_history_cannot_prove_held_inheritance() {
        let dir = positive_shape();
        let clone = tempfile::tempdir().unwrap();
        codeflow_fixture::clone(
            clone.path(),
            format!("file://{}", dir.path().display()),
            "copy",
        )
        .depth(1)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .run();
        let root = clone.path().join("copy");
        git(
            &root,
            &["fetch", "--depth=1", "origin", "main:refs/heads/main"],
        );
        refuses_both_orders(&root, "shallow");
    }

    #[test]
    fn grafted_history_cannot_prove_held_inheritance() {
        let dir = positive_shape();
        let repo = Repository::open(dir.path()).unwrap();
        let main = repo.revparse_single("main").unwrap().id();
        std::fs::create_dir_all(repo.path().join("info")).unwrap();
        std::fs::write(repo.path().join("info/grafts"), format!("{main}\n")).unwrap();
        refuses_both_orders(dir.path(), "graft");
    }

    #[test]
    fn replaced_history_cannot_prove_held_inheritance() {
        let dir = positive_shape();
        let repo = Repository::open(dir.path()).unwrap();
        let main = repo
            .revparse_single("main")
            .unwrap()
            .peel_to_commit()
            .unwrap();
        let parent = main.parent_id(0).unwrap();
        repo.reference(
            &format!("refs/replace/{}", main.id()),
            parent,
            false,
            "fixture",
        )
        .unwrap();
        refuses_both_orders(dir.path(), "replace");
    }

    #[test]
    fn a_duplicate_identity_at_a_point_refuses_held_inheritance() {
        let dir = diverged(
            Step::File(RECORD, record(UID)),
            vec![Step::File(
                "project-management/tasks/TSK-999.md",
                record(OTHER),
            )],
            vec![Step::File(
                RECORD,
                with_criterion("When run, the system shall work fast."),
            )],
        );
        refuses_both_orders(dir.path(), "another uid");
    }

    #[test]
    fn a_deleted_duplicate_identity_refuses_held_inheritance() {
        let dir = diverged(
            Step::File(RECORD, record(UID)),
            vec![Step::File(
                "project-management/tasks/TSK-999.md",
                record(OTHER),
            )],
            vec![Step::File(
                RECORD,
                with_criterion("When run, the system shall work fast."),
            )],
        );
        git(dir.path(), &["switch", "main"]);
        git(dir.path(), &["rm", "project-management/tasks/TSK-999.md"]);
        git(dir.path(), &["commit", "-m", "delete duplicate"]);
        refuses_both_orders(dir.path(), "another uid");
    }

    #[test]
    fn recovered_inheritance_refuses_doubt_below_the_first_holder() {
        let dir = diverged(
            Step::File(RECORD, record(UID)),
            vec![
                Step::File(RECORD, "---\nid: TSK-001\nstatus: [broken\n---\n".into()),
                Step::File(RECORD, record(UID)),
                Step::Delete,
            ],
            vec![
                Step::File(
                    RECORD,
                    with_criterion("When run, the system shall work fast."),
                ),
                Step::Delete,
            ],
        );
        refuses_both_orders(dir.path(), "does not parse");
    }

    #[test]
    fn equal_held_criteria_still_agree_across_status_and_epic_changes() {
        let dir = diverged(
            Step::File(RECORD, record(UID)),
            vec![Step::File(
                RECORD,
                record(UID).replace("status: todo", "status: complete"),
            )],
            vec![Step::File(
                RECORD,
                record(UID).replace("status: todo", "epic_id: EPC-001\nstatus: todo"),
            )],
        );
        for points in [[LINE, "main"], ["main", LINE]] {
            assert!(matches!(
                judge_at(dir.path(), &points).criteria,
                Authority::Held(_)
            ));
        }
    }

    #[test]
    fn held_inheritance_handles_more_than_two_points() {
        let dir = positive_shape();
        git(dir.path(), &["switch", "-c", "another", "main"]);
        save(dir.path(), "another.txt", "another unrelated commit\n");
        for points in [[LINE, "main", "another"], ["another", "main", LINE]] {
            let Authority::Held(held) = judge_at(dir.path(), &points).criteria else {
                panic!("{points:?}: inherited versions competed");
            };
            assert!(held.content.contains("work fast"));
        }
    }

    /// A point that no longer holds the task but held a version with other
    /// criteria disagrees; one that only deleted the version the other
    /// point holds does not.
    #[test]
    fn an_absent_point_disagrees_only_through_another_version_in_its_history() {
        let dir = diverged(
            Step::File(RECORD, record(UID)),
            vec![
                Step::File(RECORD, with_criterion("When run, the system shall stop.")),
                Step::Delete,
            ],
            vec![Step::Note],
        );
        match judge_at(dir.path(), &[LINE, "main"]).criteria {
            Authority::Unknown(reason) => {
                assert!(reason.contains("different versions"), "{reason}");
            }
            _ => panic!("a deleted version with other criteria was passed over"),
        }
        let dir = diverged(
            Step::File(RECORD, record(UID)),
            vec![Step::Delete],
            vec![Step::Note],
        );
        assert!(matches!(
            judge_at(dir.path(), &[LINE, "main"]).criteria,
            Authority::Held(_)
        ));
    }

    /// A point that holds no record of the task but a file that may be it
    /// and does not parse carries a doubt, which still refuses.
    #[test]
    fn a_doubt_at_a_point_without_the_record_still_gives_no_answer() {
        let dir = diverged(
            Step::Note,
            vec![Step::File(
                "project-management/tasks/TSK-999.md",
                "---\nid: TSK-001\nstatus: [unclosed\n---\n".to_string(),
            )],
            vec![Step::File(RECORD, record(UID))],
        );
        match judge_at(dir.path(), &[LINE, "main"]).criteria {
            Authority::Unknown(reason) => assert!(reason.contains("does not parse"), "{reason}"),
            _ => panic!("a doubt gave an answer"),
        }
    }

    const SECOND: &str = "project-management/tasks/TSK-002.md";
    const THIRD: &str = "1b2c3d4e-5f60-4a7b-8c9d-0e1f2a3b4c5d";
    const SHARED: &str = "When run, the system shall work.";
    const LINE_V: &str = "When run, the system shall work fast.";

    /// Task `id`'s record, carrying `uid`, with its one criterion `criterion`.
    fn task_with(id: &str, uid: &str, criterion: &str) -> String {
        record(uid)
            .replace("TSK-001", id)
            .replace("When run, the system shall work.", criterion)
    }

    fn uid_of(id: &str) -> &'static str {
        if id == "TSK-001" {
            UID
        } else {
            OTHER
        }
    }

    /// Judge task `id` at the tips `points` in the run's shared `store`.
    fn judge_in(
        store: &mut RecordStore<'_>,
        repo: &Repository,
        id: &str,
        points: &[&str],
    ) -> TaskJudgement {
        let judged: Vec<Oid> = points
            .iter()
            .map(|name| {
                repo.revparse_single(name)
                    .unwrap()
                    .peel_to_commit()
                    .unwrap()
                    .id()
            })
            .collect();
        let identity = Identity::named(id, Some(uid_of(id).to_string()), &format!("{id}.md"));
        store.judge(
            &identity,
            &judged,
            &Outside {
                head: judged[0],
                tips: &[],
                at: None,
                own: &[],
                replaced: None,
            },
        )
    }

    /// TSK-001 and TSK-002 hold the same criteria at the fork, and the line
    /// amends both to the same new criteria. `main` runs `second` on
    /// TSK-002 only, and leaves TSK-001 as the line inherited it.
    fn two_tasks(second: &dyn Fn(&std::path::Path)) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q", "-b", "main"]);
        git(root, &["config", "user.email", "t@example.com"]);
        git(root, &["config", "user.name", "t"]);
        std::fs::create_dir_all(root.join("project-management/tasks")).unwrap();
        std::fs::write(root.join(RECORD), task_with("TSK-001", UID, SHARED)).unwrap();
        std::fs::write(root.join(SECOND), task_with("TSK-002", OTHER, SHARED)).unwrap();
        git(root, &["add", "-A"]);
        git(root, &["commit", "-q", "-m", "plan both"]);
        git(root, &["branch", LINE]);
        second(root);
        git(root, &["switch", "-q", LINE]);
        std::fs::write(root.join(RECORD), task_with("TSK-001", UID, LINE_V)).unwrap();
        std::fs::write(root.join(SECOND), task_with("TSK-002", OTHER, LINE_V)).unwrap();
        git(root, &["add", "-A"]);
        git(root, &["commit", "-q", "-m", "amend both on the line"]);
        let repo = Repository::open(root).unwrap();
        let main = repo.revparse_single("main").unwrap().id();
        let line = repo.revparse_single(LINE).unwrap().id();
        assert!(!repo.graph_descendant_of(main, line).unwrap());
        assert!(!repo.graph_descendant_of(line, main).unwrap());
        dir
    }

    /// Main amends TSK-002, then restores its first criteria.
    fn main_restores_second(root: &std::path::Path) {
        save(
            root,
            SECOND,
            &task_with("TSK-002", OTHER, "When run, the system shall stop."),
        );
        save(root, SECOND, &task_with("TSK-002", OTHER, SHARED));
    }

    /// Main deletes TSK-002, then adds its first criteria again.
    fn main_reintroduces_second(root: &std::path::Path) {
        git(root, &["rm", "-q", SECOND]);
        git(root, &["commit", "-q", "-m", "delete TSK-002"]);
        save(root, SECOND, &task_with("TSK-002", OTHER, SHARED));
    }

    /// Main holds TSK-002's id with another uid for a while.
    fn main_doubts_second(root: &std::path::Path) {
        let path = "project-management/tasks/TSK-999.md";
        save(root, path, &task_with("TSK-002", THIRD, SHARED));
        git(root, &["rm", "-q", path]);
        git(root, &["commit", "-q", "-m", "delete the duplicate"]);
    }

    /// Delete both records on `main` and on the line, so neither judged
    /// point holds them and `recovered` reads their history.
    fn delete_both(root: &std::path::Path) {
        for branch in ["main", LINE] {
            git(root, &["switch", "-q", branch]);
            git(root, &["rm", "-q", RECORD, SECOND]);
            git(root, &["commit", "-q", "-m", "retire both"]);
        }
    }

    /// SEC-306-03: one store judges both tasks in both task orders and both
    /// point orders. TSK-001 inherited, so the line's criteria win; TSK-002's
    /// answer is refused with `reason`, whatever was judged before it.
    fn tasks_do_not_share_introductions(root: &std::path::Path, reason: &str) {
        let repo = Repository::open(root).unwrap();
        for ids in [["TSK-001", "TSK-002"], ["TSK-002", "TSK-001"]] {
            for points in [[LINE, "main"], ["main", LINE]] {
                let mut store = RecordStore::new(&repo);
                for id in ids {
                    match (id, judge_in(&mut store, &repo, id, &points).criteria) {
                        ("TSK-001", Authority::Held(held)) => {
                            assert!(held.content.contains("work fast"), "{ids:?} {points:?}");
                        }
                        ("TSK-002", Authority::Unknown(why)) => {
                            assert!(why.contains(reason), "{ids:?} {points:?}: {why}");
                        }
                        (id, _) => panic!("{ids:?} {points:?}: {id} took another task's answer"),
                    }
                }
            }
        }
    }

    #[test]
    fn one_tasks_proof_does_not_settle_another_tasks_restore() {
        let dir = two_tasks(&main_restores_second);
        tasks_do_not_share_introductions(dir.path(), "different versions");
    }

    #[test]
    fn one_tasks_proof_does_not_settle_another_tasks_reintroduction() {
        let dir = two_tasks(&main_reintroduces_second);
        tasks_do_not_share_introductions(dir.path(), "different versions");
    }

    #[test]
    fn one_tasks_refusal_does_not_refuse_another_task() {
        let dir = two_tasks(&main_doubts_second);
        tasks_do_not_share_introductions(dir.path(), "another uid");
    }

    #[test]
    fn recovered_tasks_do_not_share_introductions() {
        let dir = two_tasks(&main_restores_second);
        delete_both(dir.path());
        tasks_do_not_share_introductions(dir.path(), "different versions");
    }

    /// SEC-306-04: main merges the line's V, then restores the first
    /// criteria S with `change` (another epic or status), in the merge's
    /// resolution when `in_merge`; each line then deletes the record, so
    /// `recovered` decides. S was decided at the fork as well, so the line's
    /// V does not yield to it, and neither wins.
    fn recovered_restore(in_merge: bool, change: fn(&str) -> String) -> tempfile::TempDir {
        let first = record(UID).replace("status: todo", "epic_id: EPC-001\nstatus: todo");
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q", "-b", "main"]);
        git(root, &["config", "user.email", "t@example.com"]);
        git(root, &["config", "user.name", "t"]);
        std::fs::create_dir_all(root.join("project-management/tasks")).unwrap();
        save(root, RECORD, &first);
        git(root, &["branch", LINE]);
        git(root, &["switch", "-q", LINE]);
        save(
            root,
            RECORD,
            &first.replace("When run, the system shall work.", LINE_V),
        );
        git(root, &["switch", "-q", "main"]);
        if in_merge {
            git(root, &["merge", "--no-ff", "--no-commit", LINE]);
        } else {
            git(root, &["merge", "--no-ff", "-m", "take v2", LINE]);
        }
        save(root, RECORD, &change(&first));
        git(root, &["rm", "-q", RECORD]);
        git(root, &["commit", "-q", "-m", "retire on main"]);
        git(root, &["switch", "-q", LINE]);
        save(root, "later.txt", "the line advanced\n");
        git(root, &["rm", "-q", RECORD]);
        git(root, &["commit", "-q", "-m", "retire on the line"]);
        let repo = Repository::open(root).unwrap();
        let main = repo.revparse_single("main").unwrap().id();
        let line = repo.revparse_single(LINE).unwrap().id();
        assert!(!repo.graph_descendant_of(main, line).unwrap());
        assert!(!repo.graph_descendant_of(line, main).unwrap());
        dir
    }

    fn other_epic(text: &str) -> String {
        text.replace("epic_id: EPC-001", "epic_id: EPC-002")
    }

    fn other_status(text: &str) -> String {
        text.replace("status: todo", "status: blocked")
    }

    #[test]
    fn a_recovered_restore_with_another_epic_still_competes() {
        let dir = recovered_restore(false, other_epic);
        refuses_both_orders(dir.path(), "different versions");
    }

    #[test]
    fn a_recovered_restore_with_another_status_still_competes() {
        let dir = recovered_restore(false, other_status);
        refuses_both_orders(dir.path(), "different versions");
    }

    #[test]
    fn a_recovered_merge_resolution_with_another_epic_still_competes() {
        let dir = recovered_restore(true, other_epic);
        refuses_both_orders(dir.path(), "different versions");
    }

    #[test]
    fn a_recovered_merge_resolution_with_another_status_still_competes() {
        let dir = recovered_restore(true, other_status);
        refuses_both_orders(dir.path(), "different versions");
    }

    #[test]
    fn landing_refuses_grafts_and_replace_refs() {
        for replace in [false, true] {
            let dir = history(UID, UID);
            assert!(matches!(judge(dir.path(), UID).landing, Landing::Planned));
            let repo = Repository::open(dir.path()).unwrap();
            let head = repo.head().unwrap().peel_to_commit().unwrap();
            let base = head.parent_id(0).unwrap();
            if replace {
                repo.reference(&format!("refs/replace/{}", head.id()), base, false, "test")
                    .unwrap();
            } else {
                std::fs::create_dir_all(repo.path().join("info")).unwrap();
                std::fs::write(
                    repo.path().join("info/grafts"),
                    format!("{} {base}\n", head.id()),
                )
                .unwrap();
            }
            match judge(dir.path(), UID).landing {
                Landing::Unreadable(reason) => {
                    assert!(reason.contains("cannot verify"), "{reason}");
                }
                _ => panic!("overlaid history proved a landing answer"),
            }
        }
    }
    #[test]
    fn landed_evidence_refuses_grafts_and_replace_refs() {
        for replace in [false, true] {
            let dir = history(UID, UID);
            let repo = Repository::open(dir.path()).unwrap();
            let base = repo.head().unwrap().peel_to_commit().unwrap().id();
            let completed = record(UID).replace("status: todo", "status: complete");
            let head = crate::git::add_commit(
                &repo,
                &[(b"project-management/tasks/TSK-001.md", completed.as_bytes())],
            );
            assert!(matches!(
                judge(dir.path(), UID).landing,
                Landing::Landed { .. }
            ));
            if replace {
                repo.reference(&format!("refs/replace/{head}"), base, false, "test")
                    .unwrap();
            } else {
                std::fs::create_dir_all(repo.path().join("info")).unwrap();
                std::fs::write(repo.path().join("info/grafts"), format!("{head} {base}\n"))
                    .unwrap();
            }
            match judge(dir.path(), UID).landing {
                Landing::Unreadable(reason) => {
                    assert!(reason.contains("cannot verify"), "{reason}");
                }
                _ => panic!("overlaid history proved a landing answer"),
            }
        }
    }

    /// TSK-1760 (journey): 20-commit chunk merge adding 55 work records over
    /// a multi-commit history completes `RecordStore::judge` (shared
    /// `HistorySummary` + `OutsideIndex`) and `validate_workgraph` in well
    /// under 10s while still catching an outside-ref completion of one of
    /// the 55 tasks.
    #[test]
    #[allow(clippy::too_many_lines)]
    fn twenty_commit_fifty_five_added_records_judge_and_validate_fast_and_catch_outside() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(dir.path()).unwrap();
        let sig = git2::Signature::now("Bench", "bench@example.invalid").unwrap();

        let make_task = |num: usize, status: &str| -> String {
            let uid = format!("00000000-0000-4000-8000-{num:012}");
            let closeout = if status == "complete" {
                format!(
                    "\n## Closeout\n\n```yaml\nacceptance:\n  reviewed: {}\n  review: bench\n  criteria:\n    AC-1: verified | ok\n  journey: not applicable: bench\n  not_verified: none\n  follow_ups: none: bench\n  verdict: approved\n```\n",
                    "a".repeat(40)
                )
            } else {
                String::new()
            };
            format!(
                "---\nid: TSK-{num:03}\nuid: {uid}\nepic_id: null\nstandalone_reason: bench\nintegration_target: main\ntitle: Task {num}\nstatus: {status}\nwork_type: feat\nspecs: []\ndepends_on: []\ncreated: 2026-12-01\n---\n\n# TSK-{num:03}\n\n## Description\n\nUpdates `src/file_{num:03}.rs`.\n\n## Outcome\n\nafter this merges, check {num} runs\n\n## Acceptance Criteria\n\n- AC-1 check {num}\n{closeout}"
            )
        };

        let write_tree = |tasks: &std::collections::BTreeMap<String, Oid>| -> Oid {
            let mut tb = repo.treebuilder(None).unwrap();
            for (name, blob) in tasks {
                tb.insert(name, *blob, 0o100_644).unwrap();
            }
            let tasks_oid = tb.write().unwrap();
            let mut pm = repo.treebuilder(None).unwrap();
            pm.insert("tasks", tasks_oid, 0o040_000).unwrap();
            let pm_oid = pm.write().unwrap();
            let mut root = repo.treebuilder(None).unwrap();
            root.insert("project-management", pm_oid, 0o040_000)
                .unwrap();
            root.write().unwrap()
        };

        let commit = |tree_oid: Oid, parents: &[Oid], msg: &str| -> Oid {
            let tree = repo.find_tree(tree_oid).unwrap();
            let ps: Vec<_> = parents
                .iter()
                .map(|oid| repo.find_commit(*oid).unwrap())
                .collect();
            let refs: Vec<&_> = ps.iter().collect();
            repo.commit(None, &sig, &sig, msg, &tree, &refs).unwrap()
        };

        let mut tasks = std::collections::BTreeMap::new();
        for i in 1..=60 {
            let body = make_task(i, "complete");
            tasks.insert(
                format!("TSK-{i:03}.md"),
                repo.blob(body.as_bytes()).unwrap(),
            );
        }
        let mut main_tip = commit(write_tree(&tasks), &[], "chore: seed 60 tasks");
        // Build 40 historical commits on main so history walks are non-trivial.
        for h in 1..=40 {
            let note_blob = repo.blob(format!("hist {h}\n").as_bytes()).unwrap();
            let mut root = repo
                .treebuilder(Some(&repo.find_commit(main_tip).unwrap().tree().unwrap()))
                .unwrap();
            root.insert("README.md", note_blob, 0o100_644).unwrap();
            main_tip = commit(root.write().unwrap(), &[main_tip], &format!("chore: h{h}"));
        }
        repo.reference("refs/heads/main", main_tip, true, "main")
            .unwrap();

        // Plant an outside branch holding a completion of TSK-090 (one of the 55 added tasks).
        let mut outside_tasks = tasks.clone();
        let outside_body = make_task(90, "complete");
        outside_tasks.insert(
            "TSK-090.md".to_string(),
            repo.blob(outside_body.as_bytes()).unwrap(),
        );
        let outside_tip = commit(
            write_tree(&outside_tasks),
            &[main_tip],
            "feat: outside TSK-090",
        );
        repo.reference("refs/heads/outside-complete", outside_tip, true, "outside")
            .unwrap();

        // Build a 20-commit branch adding 55 new tasks (TSK-061..TSK-115).
        let mut branch_tip = main_tip;
        let mut added_views = Vec::new();
        for c in 0..20 {
            let start_idx = 61 + (c * 55) / 20;
            let end_idx = 61 + ((c + 1) * 55) / 20;
            for num in start_idx..end_idx {
                let body = make_task(num, "todo");
                let path = format!("project-management/tasks/TSK-{num:03}.md");
                tasks.insert(
                    format!("TSK-{num:03}.md"),
                    repo.blob(body.as_bytes()).unwrap(),
                );
                added_views.push(RecordView::parse(RecordKind::Task, &path, &body).unwrap());
            }
            branch_tip = commit(
                write_tree(&tasks),
                &[branch_tip],
                &format!("docs: chunk commit {c}"),
            );
        }
        repo.reference("refs/heads/chunk", branch_tip, true, "chunk")
            .unwrap();
        repo.set_head("refs/heads/chunk").unwrap();
        repo.checkout_head(Some(git2::build::CheckoutBuilder::default().force()))
            .unwrap();

        let start = std::time::Instant::now();
        let range = crate::workgraph::acceptance::Range {
            anchor: main_tip,
            head: branch_tip,
        };
        let criteria = crate::workgraph::acceptance::CriteriaBases::default();
        let mut store = RecordStore::new(&repo);
        let mut elsewhere_ids = Vec::new();
        let mut planned_count = 0usize;
        for task in &added_views {
            let verdict = crate::workgraph::acceptance::judge_in_range(
                &mut store,
                &repo,
                task,
                range,
                &criteria,
                &crate::workgraph::acceptance::Scope::default(),
            );
            match verdict.landing {
                Landing::Planned => planned_count += 1,
                Landing::Elsewhere { holder, .. } => {
                    assert!(holder.contains("outside-complete"), "{holder}");
                    elsewhere_ids.push(task.id.clone());
                }
                _ => panic!("unexpected landing variant for {}", task.id),
            }
        }
        let report = crate::validate::validate_workgraph(dir.path());
        let elapsed = start.elapsed();
        eprintln!(
            "TSK-1760 20-commit / 55-added-record work-checks regression: {:.3}s (checked={})",
            elapsed.as_secs_f64(),
            report.checked_records
        );
        assert_eq!(elsewhere_ids, vec!["TSK-090".to_string()]);
        assert_eq!(planned_count, 54);
        assert!(
            report.is_clean(),
            "expected clean workgraph, got: {:?}",
            report.issues
        );
        assert_eq!(report.checked_records, 115);
    }

    /// TSK-1760: a malformed task record in a historical commit causes
    /// `HistorySummary` to mark an anomaly and fall back to exact per-commit
    /// verification, preserving `Landing::Unreadable` doubt instead of
    /// silently answering `Planned`.
    #[test]
    fn history_summary_falls_back_on_broken_historical_record() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(dir.path()).unwrap();
        let sig = git2::Signature::now("Test", "test@example.invalid").unwrap();

        let broken = "---\nid: [TSK-001\n---\n";
        let broken_blob = repo.blob(broken.as_bytes()).unwrap();
        let mut tb1 = repo.treebuilder(None).unwrap();
        tb1.insert("TSK-999.md", broken_blob, 0o100_644).unwrap();
        let tasks1 = tb1.write().unwrap();
        let mut pm1 = repo.treebuilder(None).unwrap();
        pm1.insert("tasks", tasks1, 0o040_000).unwrap();
        let pm1_oid = pm1.write().unwrap();
        let mut root1 = repo.treebuilder(None).unwrap();
        root1
            .insert("project-management", pm1_oid, 0o040_000)
            .unwrap();
        let tree1 = repo.find_tree(root1.write().unwrap()).unwrap();
        let c1 = repo
            .commit(
                Some("HEAD"),
                &sig,
                &sig,
                "broken historical record",
                &tree1,
                &[],
            )
            .unwrap();

        // Next commit removes the broken record (so tip looks clean).
        let empty = repo.treebuilder(None).unwrap().write().unwrap();
        let tree2 = repo.find_tree(empty).unwrap();
        let p1 = repo.find_commit(c1).unwrap();
        let base = repo
            .commit(Some("HEAD"), &sig, &sig, "clean tip", &tree2, &[&p1])
            .unwrap();

        // Add TSK-001 on top of base.
        let good = record(UID);
        let good_blob = repo.blob(good.as_bytes()).unwrap();
        let mut tb3 = repo.treebuilder(None).unwrap();
        tb3.insert("TSK-001.md", good_blob, 0o100_644).unwrap();
        let tasks3 = tb3.write().unwrap();
        let mut pm3 = repo.treebuilder(None).unwrap();
        pm3.insert("tasks", tasks3, 0o040_000).unwrap();
        let pm3_oid = pm3.write().unwrap();
        let mut root3 = repo.treebuilder(None).unwrap();
        root3
            .insert("project-management", pm3_oid, 0o040_000)
            .unwrap();
        let tree3 = repo.find_tree(root3.write().unwrap()).unwrap();
        let p2 = repo.find_commit(base).unwrap();
        let head = repo
            .commit(Some("HEAD"), &sig, &sig, "add TSK-001", &tree3, &[&p2])
            .unwrap();

        let task = RecordView::parse(
            RecordKind::Task,
            "project-management/tasks/TSK-001.md",
            &good,
        )
        .unwrap();
        let mut store = RecordStore::new(&repo);
        let verdict = crate::workgraph::acceptance::judge_in_range(
            &mut store,
            &repo,
            &task,
            crate::workgraph::acceptance::Range { anchor: base, head },
            &crate::workgraph::acceptance::CriteriaBases::default(),
            &crate::workgraph::acceptance::Scope::default(),
        );
        assert!(
            matches!(verdict.landing, Landing::Unreadable(_)),
            "broken historical record must force Unreadable doubt"
        );
    }

    /// One commit of a made-up history: each path with its new text, or
    /// `None` to delete it.
    type Change<'a> = &'a [(&'a str, Option<&'a str>)];

    /// A repository whose `main` makes `commits` in order.
    fn made(commits: &[Change<'_>]) -> (tempfile::TempDir, Oid) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q", "-b", "main"]);
        git(root, &["config", "user.email", "t@example.com"]);
        git(root, &["config", "user.name", "t"]);
        std::fs::write(root.join("README.md"), "A fixture.\n").unwrap();
        git(root, &["add", "-A"]);
        git(root, &["commit", "-q", "-m", "start"]);
        for (n, changes) in commits.iter().enumerate() {
            for (path, text) in *changes {
                let full = root.join(path);
                match text {
                    Some(text) => {
                        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
                        std::fs::write(&full, text).unwrap();
                    }
                    None => std::fs::remove_file(&full).unwrap(),
                }
            }
            git(root, &["add", "-A"]);
            git(root, &["commit", "-q", "-m", &format!("step {n}")]);
        }
        let head = head_of(root);
        (dir, head)
    }

    fn head_of(root: &std::path::Path) -> Oid {
        Repository::open(root)
            .unwrap()
            .head()
            .unwrap()
            .peel_to_commit()
            .unwrap()
            .id()
    }

    /// `git mktree` with `lines` as its input, in `root`.
    fn mktree(root: &std::path::Path, lines: &str) -> String {
        use std::io::Write as _;
        let mut child = crate::git::command()
            .args(["mktree"])
            .current_dir(root)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(lines.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "git mktree");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// A chain of commits with the root `trees` in order, and each commit.
    fn chain(root: &std::path::Path, trees: &[&str]) -> Vec<Oid> {
        let mut commits: Vec<String> = Vec::new();
        for (n, tree) in trees.iter().enumerate() {
            let message = format!("step {n}");
            let mut args = vec!["commit-tree", tree, "-m", &message];
            if let Some(parent) = commits.last() {
                args.extend(["-p", parent.as_str()]);
            }
            let commit = git(root, &args);
            commits.push(commit);
        }
        commits
            .iter()
            .map(|commit| Oid::from_str(commit).unwrap())
            .collect()
    }

    /// The answers of `recovered` (the record's id) and `walk` for one task.
    type Answers = (Result<Option<String>, String>, Option<Oid>, Option<String>);

    /// What `recovered` and `walk` answer for `id` at `head`, with walk
    /// orders kept, or built afresh for each walk as before (`fresh`).
    fn answers(root: &std::path::Path, head: Oid, id: &str, fresh: bool) -> Answers {
        let repo = Repository::open(root).unwrap();
        let mut store = RecordStore::new(&repo);
        store.fresh_walks = fresh;
        let task = Identity::named(id, None, &format!("{id}.md"));
        let recovered = store
            .recovered(&task, &[head])
            .map(|found| found.map(|record| record.id));
        let walk = store.walk(&task, &[head], &[]);
        (recovered, walk.witness, walk.doubt)
    }

    const IDS: [&str; 4] = ["TSK-100", "TSK-200", "TSK-777", "TSK-999"];
    const BROKEN_TEXT: &str = "---\nid: TSK-999\nstatus: [broken\n---\n";

    /// Every id refuses at `head` with `words`, the same with kept and
    /// fresh walk orders.
    fn refuses_every_id(root: &std::path::Path, head: Oid, words: &str, what: &str) {
        for id in IDS {
            let found = answers(root, head, id, false);
            assert_eq!(found, answers(root, head, id, true), "{what}: {id}");
            let (recovered, witness, doubt) = found;
            let reason = recovered.err().unwrap_or_default();
            assert!(reason.contains(words), "{what}: {id}: {reason}");
            assert!(witness.is_none(), "{what}: {id}");
            assert!(
                doubt.as_deref().is_some_and(|doubt| doubt.contains(words)),
                "{what}: {id}: {doubt:?}"
            );
        }
    }

    /// An entry named like a task file that is not a file makes the exact
    /// walk refuse every task where it lies, beside a broken record, both
    /// gone before the newest commit: a directory with a file, an empty
    /// tree (`git mktree`), and a nested empty tree whose subtree once lay
    /// at `epics/` and once at `epics/EPC-002/`.
    #[test]
    #[allow(clippy::too_many_lines)] // Three histories built side by side.
    fn a_directory_named_like_a_record_refuses_every_task() {
        let (dir, head) = made(&[
            &[
                ("project-management/tasks/TSK-999.md", Some(BROKEN_TEXT)),
                (
                    "project-management/tasks/TSK-777.md/note.md",
                    Some("Notes.\n"),
                ),
            ],
            &[
                ("project-management/tasks/TSK-999.md", None),
                ("project-management/tasks/TSK-777.md/note.md", None),
            ],
        ]);
        let held = Repository::open(dir.path())
            .unwrap()
            .find_commit(head)
            .unwrap()
            .parent_id(0)
            .unwrap();
        refuses_every_id(
            dir.path(),
            head,
            &format!("project-management/tasks/TSK-777.md at {held} cannot be read"),
            "a directory with a file",
        );

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q", "-b", "main"]);
        git(root, &["config", "user.email", "t@example.com"]);
        git(root, &["config", "user.name", "t"]);
        std::fs::write(root.join("README.md"), "A fixture.\n").unwrap();
        std::fs::write(root.join("broken.md"), BROKEN_TEXT).unwrap();
        let readme = git(root, &["hash-object", "-w", "README.md"]);
        let broken = git(root, &["hash-object", "-w", "broken.md"]);
        let empty = mktree(root, "");
        let bare = mktree(root, &format!("100644 blob {readme}\tREADME.md\n"));
        let with = |records: &str| {
            mktree(
                root,
                &format!(
                    "100644 blob {readme}\tREADME.md\n040000 tree {records}\tproject-management\n"
                ),
            )
        };

        let tasks = mktree(
            root,
            &format!("040000 tree {empty}\tTSK-777.md\n100644 blob {broken}\tTSK-999.md\n"),
        );
        let records = mktree(root, &format!("040000 tree {tasks}\ttasks\n"));
        let commits = chain(root, &[&bare, &with(&records), &bare]);
        refuses_every_id(
            root,
            commits[2],
            &format!(
                "project-management/tasks/TSK-777.md at {} cannot be read",
                commits[1]
            ),
            "an empty tree",
        );

        let inner = mktree(root, &format!("040000 tree {empty}\tsub\n"));
        let lookalike = mktree(root, &format!("040000 tree {inner}\tTSK-777.md\n"));
        let nested = mktree(root, &format!("040000 tree {lookalike}\ttasks\n"));
        let broken_tasks = mktree(root, &format!("100644 blob {broken}\tTSK-999.md\n"));
        let at_epics = mktree(
            root,
            &format!("040000 tree {nested}\tepics\n040000 tree {broken_tasks}\ttasks\n"),
        );
        let epics = mktree(root, &format!("040000 tree {nested}\tEPC-002\n"));
        let at_epic = mktree(root, &format!("040000 tree {epics}\tepics\n"));
        let commits = chain(root, &[&bare, &with(&at_epics), &with(&at_epic), &bare]);
        refuses_every_id(
            root,
            commits[3],
            &format!(
                "project-management/epics/EPC-002/tasks/TSK-777.md at {} cannot be read",
                commits[2]
            ),
            "a nested empty tree",
        );
    }

    /// Histories with a broken record that is not the task: the exact walk
    /// answers each as before, with walk orders kept or fresh.
    #[test]
    #[allow(clippy::too_many_lines)] // Four histories and their answers.
    fn records_beside_a_broken_record_keep_their_answers() {
        const BROKEN: &str = "project-management/tasks/TSK-999.md";
        const OWN: &str = "project-management/tasks/TSK-100.md";
        const EPIC: &str = "project-management/epics/EPC-001/tasks/TSK-100.md";
        const ESCAPED: &str = "project-management/epics/\u{e9}pic \"one\"\t/tasks/TSK-100.md";
        const BAD: Option<&str> = Some(BROKEN_TEXT);
        const TODO: Option<&str> = Some("---\nid: TSK-100\nstatus: todo\n---\n");
        const CHANGED: Option<&str> = Some("---\nid: TSK-100\nstatus: in_progress\n---\n");
        // Each history, and the doubt the walk of TSK-100 meets, if any.
        let histories: [(&str, Vec<Change<'_>>, Option<&str>); 4] = [
            (
                "a removed and restored record",
                vec![
                    &[(BROKEN, BAD), (OWN, TODO)],
                    &[(OWN, None)],
                    &[(OWN, TODO), (BROKEN, None)],
                ],
                None,
            ),
            (
                "a moved record",
                vec![
                    &[(BROKEN, BAD), (OWN, TODO)],
                    &[(OWN, None), (EPIC, TODO), (BROKEN, None)],
                ],
                None,
            ),
            (
                "a double record",
                vec![
                    &[(BROKEN, BAD), (OWN, TODO), (EPIC, CHANGED)],
                    &[(EPIC, None), (BROKEN, None)],
                ],
                Some("holds 2 records of TSK-100"),
            ),
            (
                "an escaped file name",
                vec![
                    &[(BROKEN, BAD), (ESCAPED, TODO)],
                    &[(ESCAPED, None), (BROKEN, None)],
                ],
                None,
            ),
        ];
        for (what, commits, doubt) in &histories {
            let (dir, head) = made(commits);
            for id in IDS {
                assert_eq!(
                    answers(dir.path(), head, id, false),
                    answers(dir.path(), head, id, true),
                    "{what}: {id}"
                );
            }
            let (recovered, witness, found) = answers(dir.path(), head, "TSK-100", false);
            assert_eq!(recovered, Ok(Some("TSK-100".to_string())), "{what}");
            assert!(witness.is_none(), "{what}");
            match doubt {
                Some(words) => assert!(
                    found.as_deref().is_some_and(|found| found.contains(words)),
                    "{what}: {found:?}"
                ),
                None => assert_eq!(found, None, "{what}"),
            }
            for id in ["TSK-200", "TSK-777"] {
                assert_eq!(
                    answers(dir.path(), head, id, false),
                    (Ok(None), None, None),
                    "{what}: {id}"
                );
            }
            let (recovered, _, found) = answers(dir.path(), head, "TSK-999", false);
            let reason = recovered.err().unwrap_or_default();
            assert!(
                reason.contains("TSK-999.md at") && reason.contains("does not parse"),
                "{what}: {reason}"
            );
            assert!(
                found.is_some_and(|found| found.contains("does not parse")),
                "{what}"
            );
        }
    }

    /// With a broken record in the history every task walks it, and each
    /// distinct record tree is read once and the walk order made once,
    /// whatever the number of tasks judged.
    #[test]
    fn each_record_tree_is_read_once_for_every_task() {
        let mut commits: Vec<Vec<(String, Option<String>)>> = vec![vec![(
            "project-management/tasks/TSK-999.md".to_string(),
            Some(BROKEN_TEXT.to_string()),
        )]];
        for n in 0..5 {
            let id = format!("TSK-10{n}");
            commits.push(vec![(
                format!("project-management/tasks/{id}.md"),
                Some(format!("---\nid: {id}\nstatus: todo\n---\n")),
            )]);
        }
        commits.push(vec![(
            "project-management/tasks/TSK-999.md".to_string(),
            None,
        )]);
        let changes: Vec<Vec<(&str, Option<&str>)>> = commits
            .iter()
            .map(|commit| {
                commit
                    .iter()
                    .map(|(path, text)| (path.as_str(), text.as_deref()))
                    .collect()
            })
            .collect();
        let steps: Vec<Change<'_>> = changes.iter().map(Vec::as_slice).collect();
        let (dir, head) = made(&steps);
        let repo = Repository::open(dir.path()).unwrap();
        let mut trees = HashSet::new();
        let mut walk = repo.revwalk().unwrap();
        walk.push(head).unwrap();
        for commit in walk {
            let tree = repo.find_commit(commit.unwrap()).unwrap().tree().unwrap();
            let records = tree.get_name("project-management").map(|entry| entry.id());
            trees.extend(records);
        }

        let mut store = RecordStore::new(&repo);
        for n in 0..170 {
            let id = format!("TSK-{}", 300 + n);
            let task = Identity::named(&id, None, &format!("{id}.md"));
            assert!(matches!(store.recovered(&task, &[head]), Ok(None)), "{id}");
            let walk = store.walk(&task, &[head], &[]);
            assert!(walk.witness.is_none() && walk.doubt.is_none(), "{id}");
        }
        assert_eq!(store.tree_reads, trees.len());
        assert_eq!(store.order_builds, 1);
        assert!(store.held.is_empty(), "empty answers are not kept");
    }

    /// A kept walk order is used only after the commit-graph check a fresh
    /// walk starts with: after the metadata changes within a judgment, the
    /// next walk refuses with the words a fresh walk gives.
    #[test]
    fn a_kept_walk_order_refuses_after_the_commit_graph_changes() {
        let (dir, head) = made(&[
            &[("project-management/tasks/TSK-999.md", Some(BROKEN_TEXT))],
            &[("project-management/tasks/TSK-999.md", None)],
        ]);
        let root = dir.path();
        git(root, &["commit-graph", "write", "--reachable"]);
        let repo = Repository::open(root).unwrap();
        let _run = history::judgment();
        let mut store = RecordStore::new(&repo);
        let task = Identity::named("TSK-200", None, "TSK-200.md");
        let walk = store.walk(&task, &[head], &[]);
        assert!(walk.doubt.is_none(), "{:?}", walk.doubt);

        std::fs::write(root.join("README.md"), "Changed.\n").unwrap();
        git(root, &["commit", "-qam", "change"]);
        git(root, &["commit-graph", "write", "--reachable"]);
        let task = Identity::named("TSK-201", None, "TSK-201.md");
        let kept = store.walk(&task, &[head], &[]).doubt.unwrap_or_default();
        assert!(kept.contains("commit-graph changed"), "{kept}");
        // The words the walk gave before orders were kept.
        let fresh = history::revwalk(&repo)
            .err()
            .map(|error| format!("cannot read the history: {}", error.message()));
        assert_eq!(Some(kept), fresh);
        assert_eq!(store.order_builds, 1);
    }
}
