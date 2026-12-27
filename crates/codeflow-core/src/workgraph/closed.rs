//! Assess closure from the default branch's history and trusted evidence.

use std::path::Path;

use git2::{Oid, Repository};

use crate::board::merge::{Lookup, MergeIndex, MergeOnMain};
use crate::testing::gate_proof::GateProof;

use super::acceptance::blob_at;
use super::closure_criteria::{closure_criteria, ClosureCriteria};
use super::closure_history::reopened_since_landing;
use super::closure_patch::carries_reviewed_patch;
use super::closure_review::ReviewProof;
use super::lifecycle::{Graph, RecordView};
use super::{history, RecordKind};

/// A trusted source must establish both approvals and test execution
/// independently of the candidate. An ordinary local file is not authority.
pub trait ClosureEvidence {
    /// Find the review and gate evidence for this task and candidate.
    ///
    /// # Errors
    /// Evidence is absent, unreadable or untrusted.
    fn evidence(&self, task: &str, landing: &MergeOnMain) -> Result<LandingEvidence, String>;
}

/// Proof supplied by the trusted source after authenticating its inputs.
pub struct LandingEvidence {
    /// Base and head of the reviewed task work, before transport.
    pub work_base: Oid,
    pub work_head: Oid,
    pub gate: GateProof,
    pub review: ReviewProof,
}

/// The result of checking a candidate for a task.
#[derive(Debug, PartialEq, Eq)]
pub enum Closure {
    Unmerged,
    Open(String),
    LandedOnLine(MergeOnMain, ClosureCriteria),
    Closed(MergeOnMain, ClosureCriteria),
}

/// One reusable lookup over an authoritative target, shared by every task.
pub struct TaskClosures<'repo> {
    repo: &'repo Repository,
    tip: Oid,
    default_branch: bool,
    index: MergeIndex,
}

impl<'repo> TaskClosures<'repo> {
    #[must_use]
    fn new(repo: &'repo Repository, tip: Oid, default_branch: bool) -> Self {
        Self {
            repo,
            tip,
            default_branch,
            index: MergeIndex::build(repo, tip),
        }
    }

    /// Build the closure lookup on the repository's default target.
    ///
    /// # Errors
    /// The default branch or its authoritative tip cannot be read.
    pub fn on_default(repo: &'repo Repository, root: &Path) -> Result<Self, String> {
        Ok(Self::new(repo, default_tip(repo, root)?, true))
    }

    /// Build the lookup on a line which can show progress toward closure.
    #[must_use]
    pub fn on_line(repo: &'repo Repository, tip: Oid) -> Self {
        Self::new(repo, tip, false)
    }

    /// Decide closure. A candidate match, a test pass or an approval alone
    /// cannot authorize a record update.
    #[must_use]
    pub fn assess(&self, task: &RecordView, evidence: &impl ClosureEvidence) -> Closure {
        if let Some(reason) = self.index.incomplete() {
            return Closure::Open(reason.to_string());
        }
        if let Some(candidate) = self.index.task_landings(&task.id).last() {
            return self
                .check(task, candidate, evidence)
                .unwrap_or_else(Closure::Open);
        }
        let reviewed = self
            .record_at(self.tip, task)
            .ok()
            .and_then(|record| {
                let blocks = record.active_blocks();
                let [block] = blocks.as_slice() else {
                    return None;
                };
                Oid::from_str(&block.parsed.as_ref().ok()?.reviewed).ok()
            });
        match self.index.lookup(self.repo, &task.id, None, reviewed) {
            Lookup::Found(candidate) => self
                .check(task, &candidate, evidence)
                .unwrap_or_else(Closure::Open),
            Lookup::NotFound => Closure::Unmerged,
            Lookup::NotProven { detail, .. } | Lookup::Unknown(detail) => Closure::Open(detail),
        }
    }

    fn record_at(&self, at: Oid, task: &RecordView) -> Result<RecordView, String> {
        let content = blob_at(self.repo, at, &task.path)?
            .ok_or_else(|| format!("{} is missing at {at}", task.id))?;
        let record = RecordView::parse(RecordKind::Task, &task.path, &content)?;
        if record.id != task.id {
            return Err(format!("{} has a different identity at {at}", task.id));
        }
        Ok(record)
    }

    fn check(
        &self,
        task: &RecordView,
        candidate: &MergeOnMain,
        evidence: &impl ClosureEvidence,
    ) -> Result<Closure, String> {
        let landing = Oid::from_str(&candidate.commit).map_err(|error| error.to_string())?;
        let witness = candidate
            .witness
            .as_deref()
            .map(Oid::from_str)
            .transpose()
            .map_err(|error| error.to_string())?
            .unwrap_or(landing);
        if !self.index.brought_by(witness, landing) {
            return Err("the candidate did not bring the matched commit".into());
        }
        self.refuse_revert(landing)?;
        self.refuse_revert(witness)?;
        if reopened_since_landing(self.repo, landing, self.tip, task)? {
            return Err("the task reopened after this landing".into());
        }
        let proof = evidence.evidence(&task.id, candidate)?;
        self.check_transport(landing, &proof)?;
        let tree = self
            .repo
            .find_commit(landing)
            .map_err(|error| error.to_string())?
            .tree_id();
        if !proof.gate.covers(tree) || !proof.review.covers(landing, tree) {
            return Err(
                "the whole passing gate and outside approval must cover the landed result".into(),
            );
        }
        let reviewed = self.record_at(proof.work_head, task)?;
        let landed = self.record_at(landing, task)?;
        let blocks: Vec<_> = [&reviewed, &landed, task]
            .into_iter()
            .map(RecordView::active_blocks)
            .collect();
        if blocks.iter().any(|record| record.len() > 1) {
            return Err("a record contains more than one active acceptance block".into());
        }
        let blocks = blocks
            .iter()
            .flat_map(|record| record.iter().map(|block| block.parsed.as_ref()))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        let criteria = closure_criteria(&reviewed.criteria, &task.criteria, &blocks)?;
        if !criteria.required_unshown.is_empty() {
            return Err(format!(
                "required criteria not shown: {}",
                criteria.required_unshown.join(", ")
            ));
        }
        if !criteria.failed.is_empty() {
            return Err(format!("failed criteria: {}", criteria.failed.join(", ")));
        }
        if self.default_branch {
            Ok(Closure::Closed(candidate.clone(), criteria))
        } else {
            Ok(Closure::LandedOnLine(candidate.clone(), criteria))
        }
    }

    fn check_transport(&self, landing: Oid, proof: &LandingEvidence) -> Result<(), String> {
        if !carries_reviewed_patch(self.repo, proof.work_base, proof.work_head, landing)
            .map_err(|error| error.to_string())?
        {
            return Err("the landing does not carry the reviewed task change".into());
        }
        let mut commits = history::revwalk(self.repo).map_err(|error| error.to_string())?;
        commits
            .push(proof.work_head)
            .and_then(|()| commits.hide(proof.work_base))
            .map_err(|error| error.to_string())?;
        for commit in commits {
            self.refuse_revert(commit.map_err(|error| error.to_string())?)?;
        }
        Ok(())
    }

    fn refuse_revert(&self, commit: Oid) -> Result<(), String> {
        if let Some(revert) = self.index.first_revert_of(commit) {
            return Err(format!("commit {revert} reverted the reviewed work"));
        }
        Ok(())
    }
}

/// The closing decision as a reader of the task should see it.
#[must_use]
pub fn describe(closure: &Closure) -> String {
    match closure {
        Closure::Unmerged => "no merge brought the reviewed task to the default branch".into(),
        Closure::Open(reason) => reason.clone(),
        Closure::LandedOnLine(candidate, criteria) | Closure::Closed(candidate, criteria) => {
            let label = if matches!(closure, Closure::Closed(..)) {
                "closed at"
            } else {
                "landed on the line at"
            };
            let mut report = format!("{label} {}", candidate.commit);
            if !criteria.dropped.is_empty() {
                report.push_str(&format!(". Dropped: {}", criteria.dropped.join(", ")));
            }
            if !criteria.unshown.is_empty() {
                report.push_str(&format!(". Unshown: {}", criteria.unshown.join(", ")));
            }
            report
        }
    }
}

/// Describe the merge evidence behind a lifecycle refusal. The caller's
/// existing refusal remains in force when it has no authenticated reader.
/// The optional revision is the tree being validated in CI.
#[must_use]
pub fn completion_assessments<'a>(
    root: &Path,
    revision: Option<&str>,
    findings: impl IntoIterator<Item = &'a super::lifecycle::LifecycleFinding>,
    evidence: &impl ClosureEvidence,
) -> Vec<(String, Closure)> {
    let paths: Vec<&str> = findings
        .into_iter()
        .filter(|finding| missing_acceptance(finding))
        .filter_map(|finding| finding.path.as_deref())
        .collect();
    if paths.is_empty() {
        return Vec::new();
    }
    let read = || -> Result<_, String> {
        let repo = Repository::discover(root).map_err(|error| error.to_string())?;
        let head = revision
            .map(|name| {
                repo.revparse_single(name)
                    .and_then(|object| object.peel_to_commit())
                    .map(|commit| commit.id())
                    .map_err(|error| error.to_string())
            })
            .transpose()?;
        let index = TaskClosures::on_default(&repo, root)?;
        Ok(paths
            .iter()
            .map(|path| {
                let content = match head {
                    Some(head) => blob_at(&repo, head, path)
                        .and_then(|blob| blob.ok_or_else(|| format!("{path} is missing at {head}"))),
                    None => crate::board::read_in_checkout(root, path)
                        .and_then(|bytes| {
                            String::from_utf8(bytes).map_err(|error| {
                                std::io::Error::new(std::io::ErrorKind::InvalidData, error)
                            })
                        })
                        .map_err(|error| error.to_string()),
                };
                let result = content
                    .and_then(|text| RecordView::parse(RecordKind::Task, path, &text))
                    .map(|record| index.assess(&record, evidence))
                    .unwrap_or_else(Closure::Open);
                ((*path).to_string(), result)
            })
            .collect())
    };
    read().unwrap_or_else(|error| {
        paths
            .into_iter()
            .map(|path| (path.to_string(), Closure::Open(error.clone())))
            .collect()
    })
}

/// Whether this finding requires a completion block. Other state refusals
/// remain in force even when the merge proves closure.
#[must_use]
pub fn missing_acceptance(finding: &super::lifecycle::LifecycleFinding) -> bool {
    matches!(&finding.problem, super::lifecycle::LifecycleProblem::State(message)
        if message.starts_with("a complete record needs an acceptance block"))
}

/// Whether this missing acceptance block was proved through the landing.
#[must_use]
pub fn proved_acceptance(
    finding: &super::lifecycle::LifecycleFinding,
    verdicts: &[(String, Closure)],
) -> bool {
    missing_acceptance(finding)
        && verdicts.iter().any(|(path, closure)| {
            finding.path.as_deref() == Some(path.as_str()) && matches!(closure, Closure::Closed(..))
        })
}

/// The repository has no authenticated closure reader in this invocation.
pub struct NoClosureEvidence;

impl ClosureEvidence for NoClosureEvidence {
    fn evidence(&self, _task: &str, _landing: &MergeOnMain) -> Result<LandingEvidence, String> {
        Err("the whole passing gate and outside approval have not been established".into())
    }
}

/// Resolve the default target through the workgraph's normal authority.
///
/// # Errors
/// No target or a target with unreadable Git metadata.
pub fn default_tip(repo: &Repository, root: &Path) -> Result<Oid, String> {
    let reference = super::default_work_target_ref(root)
        .map_err(|error| error.to_string())?
        .ok_or("there is no default target to judge task closure")?;
    if reference.starts_with("refs/heads/")
        && !repo.remotes().map_err(|error| error.to_string())?.is_empty()
    {
        return Err("the default target has no remote-tracking ref to judge task closure".into());
    }
    repo.revparse_single(&reference)
        .and_then(|object| object.peel_to_commit())
        .map(|commit| commit.id())
        .map_err(|error| format!("cannot read the default target: {error}"))
}

/// Assess open records for status clients. Tasks without any landing
/// candidate are omitted.
///
/// # Errors
/// Repository, target or record inventory is unreadable.
pub fn pending_closures(
    root: &Path,
    evidence: &impl ClosureEvidence,
) -> Result<Vec<(String, Closure)>, String> {
    let repo = Repository::discover(root).map_err(|error| error.to_string())?;
    let graph = Graph::from_worktree(root)?;
    let index = TaskClosures::on_default(&repo, root)?;
    Ok(graph
        .records
        .values()
        .filter(|task| {
            task.kind == RecordKind::Task
                && matches!(task.status.as_str(), "todo" | "in_progress")
        })
        .filter_map(|task| match index.assess(task, evidence) {
            Closure::Unmerged => None,
            result => Some((task.id.clone(), result)),
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{gate::TEST_CONFIG_PATH, gate_proof};
    use serde_json::json;
    use sha2::{Digest, Sha256};

    const TASK: &str = "TSK-1834";
    const RECORD: &str = "project-management/tasks/TSK-1834.md";
    const CONFIG: &[u8] =
        br#"{"schema_version":"1","targets":[{"name":"journey","modes":{"full":{"command":"true"}}}]}"#;
    const OPEN: &str =
        "---\nid: TSK-1834\nstatus: todo\n---\n\n## Acceptance Criteria\n\n- AC-1 (must) The update passes.\n";

    struct Evidence<'a> {
        repo: &'a Repository,
        base: Oid,
        head: Oid,
        bad_gate: bool,
        bad_review: bool,
    }

    impl ClosureEvidence for Evidence<'_> {
        fn evidence(&self, task: &str, candidate: &MergeOnMain) -> Result<LandingEvidence, String> {
            assert_eq!(task, TASK);
            let landing = Oid::from_str(&candidate.commit).unwrap();
            let tree = self.repo.find_commit(landing).unwrap().tree_id().to_string();
            let producer = || gate_proof::HostedProducer {
                repository_id: 1,
                workflow_id: 2,
                app_id: 3,
                workflow_blob: self.base,
            };
            let config = format!("{:x}", Sha256::digest(CONFIG));
            let artifact = json!({
                "schema_version": 2, "run_id": uuid::Uuid::new_v4().to_string(),
                "revision": candidate.commit, "git_tree": tree, "config_digest": config,
                "mode": "full", "passed": !self.bad_gate, "complete": true, "clean": true,
                "generation_unchanged": true,
                "outcomes": [{"name": "journey", "state": "passed", "exit_code": 0}],
                "target_evidence": [{"name": "journey", "mode": "full", "git_tree": tree}]
            })
            .to_string();
            let gate = gate_proof::verify_hosted_gate(
                self.repo,
                landing,
                &producer(),
                &gate_proof::HostedGateAttempt {
                    producer: producer(),
                    run_id: 4,
                    latest_attempt: 1,
                    job_attempt: 1,
                    job_name: "codeflow gates",
                    job_conclusion: "success",
                    tested_revision: landing,
                    artifact_run_id: 4,
                    artifact_name: "codeflow-gate-gates-attempt-1",
                    artifact: artifact.as_bytes(),
                },
            )?;
            let receipt = json!({
                "head_sha": self.head.to_string(), "base_sha": self.base.to_string(),
                "verdict": if self.bad_review { "CHANGES" } else { "APPROVE" },
                "reviewer_independence": "outside reviewer",
                "not_verified": "none",
                "severity_counts": {"blocking": 0, "high": 0, "medium": 0, "low": 0}
            })
            .to_string();
            Ok(LandingEvidence {
                work_base: self.base,
                work_head: self.head,
                gate,
                review: super::super::closure_review::verify_landed_review(
                    self.repo, landing, receipt.as_bytes(),
                )?,
            })
        }
    }

    #[test]
    fn only_reviewed_and_green_work_on_the_default_branch_closes_the_task() {
        let dir = tempfile::tempdir().unwrap();
        let (repo, base) = crate::git::repo_with_tree(
            dir.path(),
            &[
                (RECORD.as_bytes(), OPEN.as_bytes()),
                (TEST_CONFIG_PATH.as_bytes(), CONFIG),
                (b"file", b"before"),
            ],
        );
        let head = crate::git::add_commit(&repo, &[(b"file", b"reviewed")]);
        let reviewed = repo.find_commit(head).unwrap();
        let parent = repo.find_commit(base).unwrap();
        let sig = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
        let landing = repo
            .commit(
                None,
                &sig,
                &sig,
                "fix(work): prove a landing (TSK-1834)",
                &reviewed.tree().unwrap(),
                &[&parent],
            )
            .unwrap();
        let record = RecordView::parse(RecordKind::Task, RECORD, OPEN).unwrap();
        let mut evidence = Evidence {
            repo: &repo,
            base,
            head,
            bad_gate: false,
            bad_review: false,
        };
        let index = TaskClosures::new(&repo, landing, true);
        assert!(matches!(
            index.assess(&record, &evidence),
            Closure::Closed(..)
        ));
        assert!(matches!(
            TaskClosures::new(&repo, landing, false).assess(&record, &evidence),
            Closure::LandedOnLine(..)
        ));
        assert!(matches!(
            index.assess(&record, &NoClosureEvidence),
            Closure::Open(_)
        ));
        evidence.bad_gate = true;
        assert!(matches!(index.assess(&record, &evidence), Closure::Open(_)));
        evidence.bad_gate = false;
        evidence.bad_review = true;
        assert!(matches!(index.assess(&record, &evidence), Closure::Open(_)));
        evidence.bad_review = false;
        let root = dir.path();
        repo.reference("refs/heads/main", landing, true, "fixture landing")
            .unwrap();
        let current_tree = repo.find_commit(landing).unwrap().tree().unwrap();
        let mut git_index = repo.index().unwrap();
        git_index.read_tree(&current_tree).unwrap();
        git_index.write().unwrap();
        std::fs::create_dir_all(root.join("project-management/tasks")).unwrap();
        std::fs::create_dir_all(root.join(".codeflow")).unwrap();
        std::fs::write(root.join(RECORD), OPEN).unwrap();
        std::fs::write(root.join(TEST_CONFIG_PATH), CONFIG).unwrap();
        std::fs::write(root.join("file"), "reviewed").unwrap();
        let written = super::super::status_verb::close_tasks_with_evidence(
            root, None, None, &evidence,
        )
        .unwrap();
        assert_eq!(written.len(), 1, "{written:?}");
        assert!(written[0].result.is_ok(), "{written:?}");
        let record = std::fs::read_to_string(root.join(RECORD)).unwrap();
        assert!(record.contains("status: complete\n"), "{record}");
        let without_evidence = crate::validate::validate_docs_workgraph(root);
        assert!(
            without_evidence
                .issues
                .iter()
                .any(|issue| issue.contains("needs an acceptance block")),
            "{:?}",
            without_evidence.issues
        );
        let validate = crate::validate::validate_docs_with_closure_evidence(root, &evidence);
        assert!(
            validate.issues.iter().all(|issue| !issue.contains("needs an acceptance block")),
            "{:?}",
            validate.issues
        );

        let reverted = repo
            .commit(
                None,
                &sig,
                &sig,
                &format!("Revert landing\n\nThis reverts commit {landing}."),
                &parent.tree().unwrap(),
                &[&repo.find_commit(landing).unwrap()],
            )
            .unwrap();
        assert!(matches!(
            TaskClosures::new(&repo, reverted, true)
                .assess(&RecordView::parse(RecordKind::Task, RECORD, &record).unwrap(), &evidence),
            Closure::Open(reason) if reason.contains("reverted")
        ));
    }
}
