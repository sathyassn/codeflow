//! Bind an outside approval to the tree of a landing.

use git2::{Oid, Repository};

use crate::review_receipt::{self, Expected};

use super::history;

/// The outside review covers this landing and tree.
#[derive(Debug)]
pub struct ReviewProof {
    landing: Oid,
    tree: Oid,
}

impl ReviewProof {
    /// Whether the review covers this landing and its result.
    #[must_use]
    pub fn covers(&self, landing: Oid, tree: Oid) -> bool {
        self.landing == landing && self.tree == tree
    }
}

/// Check an approved receipt acquired from an independent reviewer through
/// an authenticated source. A receipt from the branch under review does not
/// establish its own provenance.
///
/// # Errors
/// The review is missing, refused, stale, or binds to another base or tree.
pub fn verify_landed_review(
    repo: &Repository,
    landing: Oid,
    receipt: &[u8],
) -> Result<ReviewProof, String> {
    let landed = repo
        .find_commit(landing)
        .map_err(|error| format!("cannot read landing {landing}: {error}"))?;
    let base = history::parent_id(repo, &landed, 0)
        .map_err(|error| format!("cannot read the landing's comparison base: {error}"))?;
    let recorded = review_receipt::recorded(receipt);
    if recorded.verdict.as_deref() != Some("APPROVE") {
        return Err("there is no outside approval of the landed result".into());
    }
    let head = recorded
        .scope
        .head_sha
        .filter(|head| review_receipt::is_full_sha(head))
        .ok_or("the review has no readable head commit")?;
    let findings = review_receipt::check(
        receipt,
        Some(Expected {
            head: &head,
            base: &base.to_string(),
        }),
    );
    if !findings.is_empty() {
        return Err(findings
            .into_iter()
            .map(|finding| format!("{}: {}", finding.field, finding.message))
            .collect::<Vec<_>>()
            .join(", "));
    }
    let reviewed = Oid::from_str(&head)
        .and_then(|oid| repo.find_commit(oid))
        .map_err(|error| format!("cannot read the reviewed commit: {error}"))?;
    if reviewed.tree_id() != landed.tree_id() {
        return Err("the outside approval covers a different tree from the landing".into());
    }
    Ok(ReviewProof {
        landing,
        tree: landed.tree_id(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_outside_approval_needs_the_landed_tree_and_its_base() {
        let dir = tempfile::tempdir().unwrap();
        let (repo, base) = crate::git::repo_with_tree(dir.path(), &[(b"file", b"old")]);
        let base_commit = repo.find_commit(base).unwrap();
        let sig = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
        let commit = |bytes: &[u8], message| {
            let mut builder = repo.treebuilder(None).unwrap();
            builder
                .insert("file", repo.blob(bytes).unwrap(), 0o100_644)
                .unwrap();
            let tree = repo.find_tree(builder.write().unwrap()).unwrap();
            repo.commit(None, &sig, &sig, message, &tree, &[&base_commit])
                .unwrap()
        };
        let reviewed = commit(b"reviewed", "reviewed");
        let squash = commit(b"reviewed", "squashed");
        let edited = commit(b"edited", "edited");
        let receipt = |base: Oid, verdict| {
            serde_json::json!({
                "head_sha": reviewed.to_string(), "base_sha": base.to_string(),
                "verdict": verdict, "reviewer_independence": "outside reviewer",
                "not_verified": "none",
                "severity_counts": {"blocking": 0, "high": 0, "medium": 0, "low": 0}
            })
            .to_string()
        };
        let approve = receipt(base, "APPROVE");
        let tree = repo.find_commit(squash).unwrap().tree_id();
        let proof = verify_landed_review(&repo, squash, approve.as_bytes()).unwrap();
        assert!(proof.covers(squash, tree));
        assert!(!proof.covers(reviewed, tree));
        assert!(verify_landed_review(&repo, edited, approve.as_bytes()).is_err());
        assert!(verify_landed_review(&repo, squash, receipt(base, "CHANGES").as_bytes()).is_err());
        assert!(verify_landed_review(&repo, squash, receipt(edited, "APPROVE").as_bytes()).is_err());
    }
}
