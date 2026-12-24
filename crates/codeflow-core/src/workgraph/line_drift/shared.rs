//! How far each integration line stands from one target, with every commit
//! read once for all lines.
//!
//! The one-line walks search the target's history several times for each
//! line, which took seconds in a repository with many lines. [`Shared`] keeps
//! the commits it has read in memory and answers from sets. It answers only
//! where the sets settle the row beyond doubt. Without a merge base it gives
//! `None`; a shallow clone, an overlay or a missing commit is an error. In
//! both cases the caller walks as before, and the walk gives the answer.
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use git2::{Oid, Repository};

use super::history;

/// What the ancestry of a line says about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Ancestry {
    pub(super) behind: usize,
    pub(super) last_sync: Option<i64>,
    pub(super) oldest_divergent_commit: Option<i64>,
}

struct Node {
    time: i64,
    parents: Rc<[Oid]>,
}

pub(super) struct Shared<'r> {
    repo: &'r Repository,
    pub(super) target: Oid,
    commits: HashMap<Oid, Node>,
    /// Every commit the target reaches, once a line has asked.
    held: Option<Rc<HashSet<Oid>>>,
}

impl<'r> Shared<'r> {
    pub(super) fn new(repo: &'r Repository, target: Oid) -> Self {
        Self {
            repo,
            target,
            commits: HashMap::new(),
            held: None,
        }
    }

    /// The ancestry of the line at `tip`, or `None` when the walks decide.
    ///
    /// # Errors
    /// Refuses overlays, incomplete ancestry or unreadable commits.
    pub(super) fn ancestry(&mut self, tip: Oid) -> Result<Option<Ancestry>, git2::Error> {
        #[cfg(test)]
        if super::super::landings::one_by_one() {
            return Ok(None);
        }
        history::check(self.repo)?;
        let held = if let Some(held) = &self.held {
            Rc::clone(held)
        } else {
            let held = Rc::new(self.reached(self.target)?);
            self.held = Some(Rc::clone(&held));
            held
        };
        let line = self.reached(tip)?;
        // The merge bases are the shared commits that no shared commit has as
        // a parent. With exactly one, every shared commit is behind it.
        let shared: Vec<Oid> = line.intersection(&held).copied().collect();
        let inner: HashSet<Oid> = shared
            .iter()
            .flat_map(|oid| self.commits[oid].parents.iter().copied())
            .collect();
        let own = match shared.iter().filter(|oid| !inner.contains(oid)).count() {
            0 => return Ok(None),
            1 => self.first_parents_outside(tip, &held),
            _ => self.first_parents_to_chosen_base(tip)?,
        };
        let mut row = Ancestry {
            behind: held.len() - shared.len(),
            last_sync: None,
            oldest_divergent_commit: None,
        };
        for oid in own {
            let Node { time, parents } = self.node(oid)?;
            row.oldest_divergent_commit = Some(
                row.oldest_divergent_commit
                    .map_or(*time, |old| old.min(*time)),
            );
            if parents.iter().skip(1).any(|parent| held.contains(parent)) {
                row.last_sync = Some(row.last_sync.map_or(*time, |last| last.max(*time)));
            }
        }
        // An overlay or a graph that changed meanwhile: the walks refuse it.
        history::check(self.repo)?;
        Ok(Some(row))
    }

    /// The line's own first-parent commits, down to its only merge base.
    fn first_parents_outside(&self, tip: Oid, held: &HashSet<Oid>) -> Vec<Oid> {
        std::iter::successors(Some(tip), |oid| self.commits[oid].parents.first().copied())
            .take_while(|oid| !held.contains(oid))
            .collect()
    }

    /// The same, down to the base that the library picks among several. The
    /// row depends on that choice, so this is the walk of one line.
    fn first_parents_to_chosen_base(&self, tip: Oid) -> Result<Vec<Oid>, git2::Error> {
        let mut walk = history::revwalk(self.repo)?;
        walk.push(tip)?;
        walk.hide(history::merge_base(self.repo, tip, self.target)?)?;
        walk.simplify_first_parent()?;
        walk.collect()
    }

    /// Every commit `tip` reaches, itself included.
    fn reached(&mut self, tip: Oid) -> Result<HashSet<Oid>, git2::Error> {
        let mut reached = HashSet::from([tip]);
        let mut open = vec![tip];
        while let Some(oid) = open.pop() {
            let parents = Rc::clone(&self.node(oid)?.parents);
            for parent in parents.iter() {
                if reached.insert(*parent) {
                    open.push(*parent);
                }
            }
        }
        Ok(reached)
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
}
