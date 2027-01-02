//! Native edits that land in another checkout of the same repository.
//!
//! Every session works in one checkout: the main working tree or a linked
//! worktree. A file tool can name any path, so a session could change files
//! another session has not committed yet. edit-guard asks this module which
//! edit targets lie in a checkout other than the session's own, and judges
//! them under [`RULE`].
//!
//! A path belongs to the innermost checkout around it. A repository of its
//! own inside a checkout (a nested clone) is not part of that checkout; a
//! submodule is. Git's shared directory belongs to no checkout: the
//! `git.hook_integrity` rule judges it.
//!
//! What cannot be read is an error: edit-guard refuses on it where the rule
//! blocks and warns ([`unread`]) where the rule warns.

use std::path::{Path, PathBuf};

use git2::Repository;

use super::edit_guard::{absolute_target, normalized, EditError, EditRequest};
use super::{PolicyLevel, Violation};

/// The policy rule that judges an edit in another checkout.
pub const RULE: &str = "git.other_checkout_writes";

/// Where Claude Code creates the worktree of an isolated subagent.
const AGENT_WORKTREES: &str = ".claude/worktrees";

/// What the harness says about where the session works.
pub struct Session<'a> {
    /// The directory the session started in, when the harness reports one
    /// that does not follow the shell (`CLAUDE_PROJECT_DIR`).
    pub started: Option<&'a Path>,
    /// The working directory in the hook's input.
    pub cwd: &'a Path,
    /// The call comes from a subagent.
    pub subagent: bool,
}

/// An edit target in a checkout that is not the session's own.
#[derive(Debug, PartialEq, Eq)]
pub struct Crossing {
    /// The target as it resolves on disk.
    pub target: PathBuf,
    /// The checkout that holds the target.
    pub other: PathBuf,
    /// The session's own checkout.
    pub own: PathBuf,
    /// The same file in the session's own checkout, named only when an edit
    /// of it would stay there; a link on its way can lead elsewhere.
    pub same: Option<PathBuf>,
}

impl Crossing {
    /// The same file in the session's own checkout: the target's place in
    /// the other checkout, under the own one, before any check of where
    /// that path leads.
    #[must_use]
    pub fn proposed(&self) -> Option<PathBuf> {
        self.target
            .strip_prefix(&self.other)
            .ok()
            .filter(|relative| !relative.as_os_str().is_empty())
            .map(|relative| self.own.join(relative))
    }

    /// The same file this finding names, when an edit of it would pass.
    #[must_use]
    pub fn same_file(&self) -> Option<&Path> {
        self.same.as_deref()
    }

    /// The finding, at the level the shared repository's policy sets.
    #[must_use]
    pub fn violation(&self, level: PolicyLevel) -> Violation {
        let (own, other) = (
            self.own.display().to_string(),
            self.other.display().to_string(),
        );
        let here = self
            .same_file()
            .map(|same| format!("; the same file there is `{}`", same.display()))
            .unwrap_or_default();
        Violation::new(
            RULE,
            level,
            format!(
                "the file edit of `{}` lands in `{other}`, another checkout of this \
                 repository, instead of `{own}`, where this session works{here}",
                self.target.display()
            ),
            crate::remedy::OTHER_CHECKOUT_WRITE.with(&[("other", &other), ("own", &own)]),
        )
    }
}

/// The finding for an edit whose checkout cannot be worked out, where the
/// rule does not refuse.
#[must_use]
pub fn unread(error: &EditError, level: PolicyLevel) -> Violation {
    Violation::new(
        RULE,
        level,
        format!("cannot tell which checkout of this repository the file edit lands in: {error}"),
        crate::remedy::OTHER_CHECKOUT_UNREAD.remedy(),
    )
}

/// Read the session checkout's `git.other_checkout_writes` level without
/// failing on an unreadable sibling worktree registration. Returns `Ok(None)`
/// when `started` does not name a repository (absent, missing on disk, or
/// outside Git), `Ok(Some(level))` when its landed policy was read, and
/// `Err(why)` when the session checkout's repository or policy could not be
/// established.
///
/// # Errors
/// Returns an error when `started` cannot be inspected, its Git repository
/// cannot be opened or has no worktree, or its landed policy cannot be loaded.
pub fn session_policy_level(
    started: Option<&Path>,
    root: &Path,
    root_level: PolicyLevel,
) -> Result<Option<PolicyLevel>, String> {
    let Some(dir) = started.filter(|dir| dir.is_absolute()) else {
        return Ok(None);
    };
    if crate::absence::cannot_exist(dir)
        .map_err(|error| format!("cannot inspect {}: {error}", dir.display()))?
    {
        return Ok(None);
    }
    let Some(repo) = super::repo::open(dir)? else {
        return Ok(None);
    };
    let own = repo
        .workdir()
        .ok_or_else(|| "session repository has no worktree".to_string())?;
    if own == root {
        return Ok(Some(root_level));
    }
    let landed = super::landed_policy::load(own)?;
    Ok(Some(landed.policy.git.other_checkout_writes))
}

/// A directory's identity, which an alias of its path cannot change.
#[cfg(unix)]
type Identity = (u64, u64);

#[cfg(unix)]
fn identity(dir: &Path) -> Option<Identity> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(dir)
        .ok()
        .map(|meta| (meta.dev(), meta.ino()))
}

/// Windows paths are compared in their canonical spelling only.
#[cfg(not(unix))]
type Identity = std::convert::Infallible;

#[cfg(not(unix))]
fn identity(_dir: &Path) -> Option<Identity> {
    None
}

struct Checkout {
    root: PathBuf,
    identity: Option<Identity>,
    linked: bool,
}

/// The checkouts that share one Git directory.
struct Family {
    common: PathBuf,
    checkouts: Vec<Checkout>,
}

/// The checkout around a path.
#[derive(Clone, PartialEq, Eq)]
struct Held {
    root: PathBuf,
    linked: bool,
}

fn resolved(path: &Path) -> Result<PathBuf, String> {
    normalized(path, true).map_err(|error| error.to_string())
}

fn has_marker(dir: &Path) -> Result<bool, String> {
    let marker = dir.join(".git");
    crate::absence::cannot_exist(&marker)
        .map(|absent| !absent)
        .map_err(|error| format!("cannot inspect {}: {error}", marker.display()))
}

impl Family {
    /// The family of the repository at or above `dir`.
    fn of(dir: &Path) -> Result<Option<Self>, String> {
        let Some(repo) = super::repo::open(dir)? else {
            return Ok(None);
        };
        let mut checkouts: Vec<Checkout> = Vec::new();
        let mut add = |root: PathBuf, linked: bool| {
            if !checkouts.iter().any(|known| known.root == root) {
                checkouts.push(Checkout {
                    identity: identity(&root),
                    root,
                    linked,
                });
            }
        };
        for admin in super::repo::registrations(&repo)? {
            if let Some(root) = super::repo::checked_registration(&admin)? {
                add(resolved(&root)?, true);
            }
        }
        let main = Repository::open(repo.commondir()).map_err(|error| {
            format!(
                "cannot open main checkout {}: {}",
                repo.commondir().display(),
                error.message()
            )
        })?;
        for workdir in [repo.workdir(), main.workdir()].into_iter().flatten() {
            // For a separate Git directory without `core.worktree`, libgit2
            // names that directory's parent, which is no checkout.
            if has_marker(workdir)? {
                add(resolved(workdir)?, false);
            }
        }
        Ok(Some(Self {
            common: resolved(repo.commondir())?,
            checkouts,
        }))
    }

    fn at(&self, dir: &Path) -> Option<Held> {
        let held = |checkout: &Checkout| Held {
            root: checkout.root.clone(),
            linked: checkout.linked,
        };
        if let Some(found) = self.checkouts.iter().find(|known| known.root == dir) {
            return Some(held(found));
        }
        let here = identity(dir)?;
        self.checkouts
            .iter()
            .find(|known| known.identity == Some(here))
            .map(held)
    }

    /// The checkout of this family that holds the resolved `path`: the
    /// first one met on the way up, unless a repository of its own or the
    /// shared Git directory comes first.
    fn holding(&self, path: &Path) -> Result<Option<Held>, String> {
        let present = crate::absence::deepest_entry(path)
            .map_err(|error| format!("cannot inspect {}: {error}", path.display()))?;
        for dir in present.ancestors() {
            if dir == self.common {
                return Ok(None);
            }
            if let Some(found) = self.at(dir) {
                return Ok(Some(found));
            }
            if has_marker(dir)? {
                match self.nested(dir)? {
                    Nested::Part => {}
                    Nested::Foreign => return Ok(None),
                    Nested::Unlisted => {
                        return Ok(Some(Held {
                            root: dir.to_path_buf(),
                            linked: true,
                        }))
                    }
                }
            }
        }
        Ok(None)
    }

    /// What the `.git` marker in `dir`, no listed checkout, stands for.
    fn nested(&self, dir: &Path) -> Result<Nested, String> {
        match super::repo::open(dir) {
            Ok(Some(repo)) => {
                super::repo::current_branch_name(&repo)?;
                // A submodule's Git directory lies in the shared one.
                Ok(if resolved(repo.commondir())?.starts_with(&self.common) {
                    Nested::Part
                } else {
                    Nested::Foreign
                })
            }
            Ok(None) => Ok(Nested::Part),
            Err(error) => {
                // A worktree folder whose registration was pruned still names
                // an absent directory under `<common>/worktrees`. Any other
                // unreadable marker (invalid HEAD, unreadable config, or a
                // mismatched registration) returns its error so edit-guard
                // refuses it at `block` instead of treating it as part of an
                // ancestor checkout.
                let named = crate::bounded_file::read_bounded_regular(&dir.join(".git"), 4096)
                    .ok()
                    .and_then(|bytes| crate::git::name::gitfile_dir(&bytes))
                    .and_then(|named| resolved(&dir.join(named)).ok());
                if named.is_some_and(|named| {
                    named.starts_with(self.common.join("worktrees"))
                        && crate::absence::cannot_exist(&named).unwrap_or(false)
                }) {
                    Ok(Nested::Unlisted)
                } else {
                    Err(error)
                }
            }
        }
    }

    /// The session's own checkout in this family.
    ///
    /// A session started in a linked worktree keeps it wherever its shell
    /// goes. An isolated subagent works in the worktree the harness made for
    /// it. A session started in the main checkout works where the hook's
    /// input says, since the harness reports the main checkout as the start
    /// of a session it runs in a worktree too.
    fn own(&self, session: &Session<'_>, started: Option<&Path>) -> Result<Option<Held>, String> {
        let current = self.holding(&resolved(session.cwd)?)?;
        let started = match started {
            Some(dir) => self.holding(&resolved(dir)?)?,
            None => None,
        };
        Ok(match (started, current) {
            (Some(started), Some(current)) => {
                let isolated = session.subagent
                    && current.linked
                    && current
                        .root
                        .parent()
                        .is_some_and(|dir| dir.ends_with(AGENT_WORKTREES));
                Some(if started.linked && !isolated {
                    started
                } else {
                    current
                })
            }
            (started, current) => current.or(started),
        })
    }
}

enum Nested {
    /// Part of the checkout around it.
    Part,
    /// A repository of its own.
    Foreign,
    /// A checkout of this family that Git no longer lists.
    Unlisted,
}

/// One place an edit lands: the path to name, and the path whose checkout
/// is asked for.
struct Place {
    named: PathBuf,
    within: PathBuf,
}

/// Where an edit of `absolute` lands: the file it resolves to and, when the
/// name itself is a link, the folder that holds the link, since a tool can
/// replace or delete the link instead of following it.
fn places(absolute: &Path) -> Result<Vec<Place>, String> {
    let target = resolved(absolute)?;
    let mut places = vec![Place {
        named: target.clone(),
        within: target,
    }];
    if let (Some(parent), Some(name)) = (absolute.parent(), absolute.file_name()) {
        let folder = resolved(parent)?;
        let named = folder.join(name);
        let unread = |error| format!("cannot inspect {}: {error}", named.display());
        if !crate::absence::cannot_exist(&named).map_err(unread)?
            && std::fs::symlink_metadata(&named)
                .map_err(unread)?
                .file_type()
                .is_symlink()
        {
            places.push(Place {
                named,
                within: folder,
            });
        }
    }
    Ok(places)
}

/// The targets of `request` in a checkout that is not the session's own,
/// one per target. `root` is the repository root of the session's working
/// directory. A session outside a repository owns no checkout of it, so its
/// edits there are not judged.
///
/// # Errors
/// A path, a checkout or a worktree registration cannot be read.
pub fn crossings(
    request: &EditRequest,
    session: &Session<'_>,
    root: &Path,
    home: &Path,
) -> Result<Vec<Crossing>, EditError> {
    find(request, session, root, home).map_err(EditError)
}

fn find(
    request: &EditRequest,
    session: &Session<'_>,
    root: &Path,
    home: &Path,
) -> Result<Vec<Crossing>, String> {
    // A start folder that is gone names no checkout.
    let started = match session.started.filter(|dir| dir.is_absolute()) {
        Some(dir)
            if !crate::absence::cannot_exist(dir)
                .map_err(|error| format!("cannot inspect {}: {error}", dir.display()))? =>
        {
            Some(dir)
        }
        _ => None,
    };
    // Each family once, with the session's own checkout in it.
    let mut read: Vec<(PathBuf, Option<usize>)> = Vec::new();
    let mut families: Vec<(Family, Option<Held>)> = Vec::new();
    let mut found = Vec::new();
    for path in &request.paths {
        let absolute = absolute_target(path, session.cwd, home);
        let places = places(&absolute)?;
        let mut owners = super::repo::target_roots(&absolute, root)?;
        owners.extend(started.map(Path::to_path_buf));
        let mut crossing = None;
        for owner in owners {
            let index = if let Some((_, index)) = read.iter().find(|(known, _)| *known == owner) {
                *index
            } else {
                let mut index = None;
                if let Some(family) = Family::of(&owner)? {
                    index = families
                        .iter()
                        .position(|(known, _)| known.common == family.common);
                    if index.is_none() {
                        let own = family.own(session, started)?;
                        index = Some(families.len());
                        families.push((family, own));
                    }
                }
                read.push((owner, index));
                index
            };
            let Some((family, Some(own))) = index.map(|index| &families[index]) else {
                continue;
            };
            for place in &places {
                if let Some(other) = family.holding(&place.within)?.filter(|other| other != own) {
                    let mut found = Crossing {
                        target: place.named.clone(),
                        other: other.root,
                        own: own.root.clone(),
                        same: None,
                    };
                    found.same = found
                        .proposed()
                        .filter(|proposed| stays_in(family, own, proposed));
                    crossing = Some(found);
                    break;
                }
            }
            if crossing.is_some() {
                break;
            }
        }
        found.extend(crossing);
    }
    Ok(found)
}

/// Whether an edit of `proposed` would land in the session's own checkout,
/// judged as the rule judges an edit: where the path leads and, for a link,
/// where it lies. A path that leads elsewhere, or that cannot be read, is
/// never offered as the place for the edit.
fn stays_in(family: &Family, own: &Held, proposed: &Path) -> bool {
    places(proposed).is_ok_and(|places| {
        places.iter().all(|place| {
            family
                .holding(&place.within)
                .is_ok_and(|held| held.as_ref() == Some(own))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crossing(target: &str) -> Crossing {
        Crossing {
            target: PathBuf::from(target),
            other: PathBuf::from("/repo"),
            own: PathBuf::from("/repo/.worktrees/w"),
            same: None,
        }
    }

    #[test]
    fn the_same_file_is_proposed_under_the_own_checkout() {
        assert_eq!(
            crossing("/repo/src/a/new.rs").proposed(),
            Some(PathBuf::from("/repo/.worktrees/w/src/a/new.rs"))
        );
        // The other checkout itself has no file to name.
        assert_eq!(crossing("/repo").proposed(), None);
    }

    #[test]
    fn the_message_names_the_same_file_only_once_it_is_vetted() {
        let mut found = crossing("/repo/README.md");
        let unvetted = found.violation(PolicyLevel::Block).message;
        assert!(!unvetted.contains("the same file"), "{unvetted}");
        assert!(unvetted.contains("`/repo/.worktrees/w`"), "{unvetted}");
        found.same = found.proposed();
        let message = found.violation(PolicyLevel::Block).message;
        // The file is joined to the folder with the platform's separator.
        let named = format!(
            "the same file there is `/repo/.worktrees/w{}README.md`",
            std::path::MAIN_SEPARATOR
        );
        assert!(message.contains(&named), "{named} missing: {message}");
    }
}
