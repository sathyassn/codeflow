//! Whether each of many branch tips has landed on one target, with one read
//! of the commits and of their changed paths for all tips.
//!
//! [`readiness::landed`](super::readiness) judges one tip alone: it walks the
//! target's history and diffs its commits again for each branch, which took
//! most of the session start in a repository with many branches. [`Landings`]
//! gives the same verdicts over shared reads: commits stay in memory, and one
//! `git diff-tree` names the changed paths of all of them. `git cherry` still
//! decides every landing by patch. Whatever cannot be read here (a shallow
//! clone, an overlay, a missing object, a failed process) is judged by the
//! one-tip check, so the answer never depends on which of the two ran.
//! Nothing is kept past the value's own life.
use std::collections::{BTreeSet, BinaryHeap, HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;

use git2::{Oid, Repository};

use super::{history, readiness};

/// How many more shared commits are read after the two sides have met below
/// their oldest own commit, as Git does for commits with uneven dates.
const SLOP: usize = 5;

const TIP: u8 = 1;
const TARGET: u8 = 2;
const BOTH: u8 = TIP | TARGET;

struct Node {
    time: i64,
    parents: Rc<[Oid]>,
}

/// What a tip holds beyond its target.
enum Range {
    /// Nothing: the tip is an ancestor of the target.
    Contained,
    /// A merge commit, which `git cherry` never proves landed.
    Merged,
    /// These commits, none of them a merge.
    Added(Rc<[Oid]>),
}

/// Commits only the tip reaches, and commits only the target reaches.
type Sides = (Vec<Oid>, Vec<Oid>);

pub(super) struct Landings<'r> {
    repo: &'r Repository,
    repo_root: &'r Path,
    commits: HashMap<Oid, Node>,
    /// The changed-path digest per commit; `None` for one that changes nothing.
    paths: HashMap<Oid, Option<u64>>,
    /// By target, then tip.
    ranges: HashMap<(Oid, Oid), Range>,
    /// By target: the digests of every commit it holds beyond some tip.
    upstream: HashMap<Oid, HashSet<u64>>,
    /// By target: its first-parent line, `None` when it cannot be read.
    lines: HashMap<Oid, Option<HashSet<Oid>>>,
    /// Shared target digests if a range falls back to the one-tip check.
    fallback: HashMap<Oid, readiness::Reachable>,
}

impl<'r> Landings<'r> {
    pub(super) fn new(repo: &'r Repository, repo_root: &'r Path) -> Self {
        Self {
            repo,
            repo_root,
            commits: HashMap::new(),
            paths: HashMap::new(),
            ranges: HashMap::new(),
            upstream: HashMap::new(),
            lines: HashMap::new(),
            fallback: HashMap::new(),
        }
    }

    /// Read what the verdicts on `tips` against `target` need, in one pass
    /// over the commits and at most one process. A tip that cannot be read
    /// is left out, and [`Self::landed`] then judges it alone.
    #[cfg(test)]
    pub(super) fn prepare(&mut self, target: Oid, tips: impl IntoIterator<Item = Oid>) {
        self.prepare_all([(target, tips.into_iter().collect())]);
    }

    /// [`Self::prepare`] for several targets at once, with at most one
    /// process for all of them, so the count does not grow with the lines.
    pub(super) fn prepare_all(&mut self, batches: impl IntoIterator<Item = (Oid, Vec<Oid>)>) {
        #[cfg(test)]
        if one_by_one() {
            return;
        }
        if history::is_shallow(self.repo) != Ok(false) {
            return;
        }
        let mut own = HashSet::new();
        let mut planned = Vec::new();
        for (target, tips) in batches {
            let mut theirs = HashSet::new();
            let mut ranges = Vec::new();
            for tip in tips {
                if tip == target || self.ranges.contains_key(&(target, tip)) {
                    continue;
                }
                let Ok(sides) = self.sides(tip, target) else {
                    continue;
                };
                let range = match sides {
                    None => Range::Contained,
                    Some((added, _)) if added.iter().any(|oid| self.is_merge(*oid)) => {
                        Range::Merged
                    }
                    Some((added, upstream)) => {
                        // `git cherry` compares against non-merge commits only.
                        theirs.extend(upstream.into_iter().filter(|oid| !self.is_merge(*oid)));
                        own.extend(added.iter().copied());
                        Range::Added(added.into())
                    }
                };
                ranges.push(((target, tip), range));
            }
            planned.push((target, theirs, ranges));
        }
        let missing: BTreeSet<Oid> = own
            .iter()
            .chain(planned.iter().flat_map(|(_, theirs, _)| theirs))
            .filter(|oid| !self.paths.contains_key(*oid))
            .copied()
            .collect();
        if !missing.is_empty() {
            let Ok(read) = changed_paths(self.repo_root, &missing) else {
                return;
            };
            self.paths.extend(read);
        }
        for (target, theirs, ranges) in planned {
            // Two targets can name one commit, so a later call adds to the first.
            let digests = self.digests(theirs);
            self.upstream.entry(target).or_default().extend(digests);
            self.ranges.extend(ranges);
        }
    }

    /// The verdict of the one-tip check, from the shared reads where
    /// [`Self::prepare`] could make them.
    pub(super) fn landed(&mut self, tip: Oid, target: Oid) -> bool {
        self.shared_verdict(tip, target).unwrap_or_else(|| {
            // The reads as they were checked each tip alone, without the
            // shared digest, which the session-start count compares against.
            #[cfg(test)]
            if one_by_one() {
                return readiness::landed(self.repo, self.repo_root, tip, target);
            }
            let reachable = self.fallback.entry(target).or_default();
            readiness::landed_within(self.repo, self.repo_root, tip, target, Some(reachable))
        })
    }

    /// `None` when the shared reads do not settle it.
    fn shared_verdict(&mut self, tip: Oid, target: Oid) -> Option<bool> {
        // The one-tip check refuses a history whose metadata changed during
        // the run, and a shallow cut anywhere in the range; so does this one,
        // by handing the tip to it.
        if history::check(self.repo).is_err() || history::is_shallow(self.repo) != Ok(false) {
            return None;
        }
        let added = match self.ranges.get(&(target, tip))? {
            Range::Merged => return Some(false),
            // A tip on the target's own first-parent line added nothing.
            Range::Contained => {
                let repo = self.repo;
                let line = self
                    .lines
                    .entry(target)
                    .or_insert_with(|| readiness::first_parent_line(repo, target));
                return Some(line.as_ref().is_some_and(|line| !line.contains(&tip)));
            }
            Range::Added(added) => Rc::clone(added),
        };
        let (target_name, tip_name) = (target.to_string(), tip.to_string());
        let mut wanted = Vec::with_capacity(added.len());
        for oid in added.iter() {
            match self.paths.get(oid)? {
                Some(digest) => wanted.push(*digest),
                // A commit that changes nothing: Git decides alone.
                None => {
                    return Some(readiness::spawned_cherry_landed(
                        self.repo_root,
                        &target_name,
                        &tip_name,
                    ))
                }
            }
        }
        let upstream = self.upstream.get(&target)?;
        if !wanted.iter().all(|digest| upstream.contains(digest)) {
            return Some(false);
        }
        // `upstream` serves every tip. A candidate is checked against the
        // commits beyond this tip alone before a process is started for it.
        let Ok(Some((_, beyond))) = self.sides(tip, target) else {
            return None;
        };
        let beyond: Vec<Oid> = beyond
            .into_iter()
            .filter(|oid| !self.is_merge(*oid))
            .collect();
        let beyond = self.digests(beyond);
        Some(
            wanted.iter().all(|digest| beyond.contains(digest))
                && readiness::cherry_all_equivalent(self.repo_root, &target_name, &tip_name),
        )
    }

    fn digests(&self, commits: impl IntoIterator<Item = Oid>) -> HashSet<u64> {
        commits
            .into_iter()
            .filter_map(|oid| *self.paths.get(&oid)?)
            .collect()
    }

    /// Whether a commit already read has several parents.
    fn is_merge(&self, oid: Oid) -> bool {
        self.commits
            .get(&oid)
            .is_some_and(|node| node.parents.len() > 1)
    }

    fn node(&mut self, oid: Oid) -> Result<&Node, git2::Error> {
        use std::collections::hash_map::Entry;
        match self.commits.entry(oid) {
            Entry::Occupied(known) => Ok(known.into_mut()),
            Entry::Vacant(slot) => {
                #[cfg(test)]
                history::HISTORY_STEPS.with(|steps| steps.set(steps.get() + 1));
                let commit = self.repo.find_commit(oid)?;
                Ok(slot.insert(Node {
                    time: commit.time().seconds(),
                    parents: history::parents(self.repo, &commit)?.into(),
                }))
            }
        }
    }

    /// The commits only `tip` reaches and those only `target` reaches, or
    /// `None` when `target` reaches `tip`. Newest first, each side marks what
    /// it reaches until only shared commits are left. That finds a contained
    /// tip whatever the commit dates are: no commit between the two is shared.
    /// A commit that only one side reaches and that cannot be read is an
    /// error, also when the target is known to reach `tip`.
    fn sides(&mut self, tip: Oid, target: Oid) -> Result<Option<Sides>, git2::Error> {
        let mut marks = HashMap::from([(tip, TIP), (target, TARGET)]);
        // Queued commits that only one side is known to reach.
        let mut open = HashSet::from([tip, target]);
        let mut queue = BinaryHeap::from([
            (self.node(tip)?.time, tip),
            (self.node(target)?.time, target),
        ]);
        let (mut oldest, mut slop) = (i64::MAX, SLOP);
        while let Some((time, oid)) = queue.pop() {
            let mark = marks[&oid];
            if mark != BOTH {
                open.remove(&oid);
                oldest = oldest.min(time);
            } else if open.is_empty() && time < oldest {
                if slop == 0 {
                    break;
                }
                slop -= 1;
            } else {
                slop = SLOP;
            }
            let parents = Rc::clone(&self.node(oid)?.parents);
            for parent in parents.iter() {
                let known = marks.entry(*parent).or_insert(0);
                if *known | mark == *known {
                    continue;
                }
                *known |= mark;
                if *known == BOTH {
                    open.remove(parent);
                } else {
                    open.insert(*parent);
                }
                queue.push((self.node(*parent)?.time, *parent));
            }
        }
        // Said only now: the other sides of the target had to be read too, as
        // the search for one tip reads them before it answers.
        if marks[&tip] == BOTH {
            return Ok(None);
        }
        let side = |wanted: u8| {
            marks
                .iter()
                .filter(|(_, mark)| **mark == wanted)
                .map(|(oid, _)| *oid)
                .collect()
        };
        Ok(Some((side(TIP), side(TARGET))))
    }
}

/// The changed-path digest of each of `commits`, from one `git diff-tree`.
/// Never fetches: a partial clone that lacks an object is an error here.
fn changed_paths(
    repo_root: &Path,
    commits: &BTreeSet<Oid>,
) -> Result<HashMap<Oid, Option<u64>>, String> {
    history::check_command(repo_root)?;
    #[cfg(test)]
    readiness::SPAWNS.with(|spawns| spawns.set(spawns.get() + 1));
    let input: String = commits
        .iter()
        .flat_map(|oid| [oid.to_string(), "\n".to_string()])
        .collect();
    let mut command = history::command();
    command
        .arg("-C")
        .arg(repo_root)
        .env("GIT_NO_LAZY_FETCH", "1")
        .args([
            "diff-tree",
            "--stdin",
            "--always",
            "--root",
            "-r",
            "-z",
            "--raw",
            "--no-renames",
            "--ignore-submodules=none",
        ]);
    let out = crate::git::output_with_input(&mut command, input.as_bytes())
        .map_err(|error| error.to_string())?;
    if !out.status.success() {
        return Err(format!("git diff-tree ended with {}", out.status));
    }
    parse_raw(&out.stdout, commits)
}

/// Read `diff-tree --stdin --raw -z`: per commit its id, then for each
/// changed path a field that starts with `:` and the path itself. Every
/// commit must be named, in the order asked.
fn parse_raw(output: &[u8], commits: &BTreeSet<Oid>) -> Result<HashMap<Oid, Option<u64>>, String> {
    let unexpected = || "git diff-tree gave an unexpected answer".to_string();
    let body = output.strip_suffix(b"\0").ok_or_else(unexpected)?;
    let mut fields = body.split(|byte| *byte == 0).peekable();
    let mut read = HashMap::with_capacity(commits.len());
    for oid in commits {
        if fields.next() != Some(oid.to_string().as_bytes()) {
            return Err(unexpected());
        }
        let mut paths = Vec::new();
        while fields.next_if(|field| field.starts_with(b":")).is_some() {
            paths.push(readiness::patch_id_path(
                fields.next().ok_or_else(unexpected)?,
            ));
        }
        read.insert(*oid, readiness::paths_digest(paths));
    }
    if fields.next().is_some() {
        return Err(unexpected());
    }
    Ok(read)
}

/// Test only: whether this thread reads as before the shared reads, one
/// branch and one record at a time.
#[cfg(test)]
pub(super) fn one_by_one() -> bool {
    tests::ONE_BY_ONE.with(std::cell::Cell::get)
}

#[cfg(test)]
#[path = "landings_tests.rs"]
mod tests;
