//! `repository.people`: whether a repository allows names in its records
//! (ADR-NNNN point 8).
//!
//! The setting is the `[people]` table of TSK-1792
//! (`workgraph::people::People`). This version is built before TSK-1792 is
//! on `main`, so it reports the fact as not supported, which a screen reads
//! as "names not allowed". When `main` with TSK-1792 is merged into this
//! branch, `policy` reads `People::of(repo_root)` instead: `names_allowed`
//! is `true` for a private repository and for a public one whose `names`
//! list is not empty, and `visibility` is `private` only when the working
//! copy and the default branch both say so, by TSK-1792's own rule.

use std::path::Path;

use super::doc::{Fact, PeoplePolicy};
use super::export::missing;
use super::model::ReasonKey;

/// The people setting of the repository at `repo_root`.
#[must_use]
pub fn policy(_repo_root: &Path) -> Fact<PeoplePolicy> {
    missing(
        ReasonKey::NotSupportedByVersion,
        "not supported by this version",
        None,
        None,
    )
}
