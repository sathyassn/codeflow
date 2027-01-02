//! Report closure from a landing and the board's hosted check results.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

use git2::{Oid, Repository};

use crate::board::merge::{Lookup, MergeIndex, MergeOnMain};
use crate::board::online::{closure_checks, ClosureChecks};

use super::acceptance::{blob_at, later_change};
use super::closure_criteria::{closure_criteria, ClosureCriteria};
use super::closure_history::reopened_since_landing;
use super::closure_patch::{carries_exact_reviewed_patch, carries_reviewed_patch};
use super::lifecycle::{Graph, RecordView};
use super::{history, RecordKind};

/// Closure from a reader's perspective. The record's status remains under
/// the ordinary lifecycle rules.
#[derive(Debug, PartialEq, Eq)]
pub enum Closure {
    Unmerged,
    Open(String),
    LandedOnLine(ClosureResult),
    Closed(ClosureResult),
}

#[derive(Debug, PartialEq, Eq)]
pub struct ClosureResult {
    pub landing: MergeOnMain,
    pub check: String,
    pub reviewer: String,
    pub criteria: ClosureCriteria,
}

/// One reusable lookup over a target, shared by every task.
pub struct TaskClosures<'repo> {
    repo: &'repo Repository,
    tip: Oid,
    default_branch: bool,
    index: MergeIndex,
}

impl<'repo> TaskClosures<'repo> {
    fn new(repo: &'repo Repository, tip: Oid, default_branch: bool) -> Self {
        Self {
            repo,
            tip,
            default_branch,
            index: MergeIndex::build(repo, tip),
        }
    }

    /// Build the lookup on a line which can show progress toward closure.
    #[must_use]
    pub fn on_line(repo: &'repo Repository, tip: Oid) -> Self {
        Self::new(repo, tip, false)
    }

    /// Report closure, using the host only once a landing candidate is found.
    #[must_use]
    pub fn assess(
        &self,
        task: &RecordView,
        host: &impl Fn(&MergeOnMain) -> Result<ClosureChecks, String>,
    ) -> Closure {
        if matches!(task.status.as_str(), "blocked" | "cancelled") {
            return Closure::Open(format!("the task is {}", task.status));
        }
        if let Some(reason) = self.index.incomplete() {
            return Closure::Open(reason.to_string());
        }
        if let Some(candidate) = self.index.task_landings(&task.id).last() {
            return self
                .check(task, candidate, host)
                .unwrap_or_else(Closure::Open);
        }
        let reviewed = self.record_at(self.tip, task).ok().and_then(|record| {
            let blocks = record.active_blocks();
            let [block] = blocks.as_slice() else {
                return None;
            };
            Oid::from_str(&block.parsed.as_ref().ok()?.reviewed).ok()
        });
        match self.index.lookup(self.repo, &task.id, None, reviewed) {
            Lookup::Found(candidate) => self
                .check(task, &candidate, host)
                .unwrap_or_else(Closure::Open),
            Lookup::NotFound => Closure::Unmerged,
            Lookup::NotProven { detail, .. } | Lookup::Unknown(detail) => Closure::Open(detail),
        }
    }

    fn record_at(&self, at: Oid, task: &RecordView) -> Result<RecordView, String> {
        let content = blob_at(self.repo, at, &task.path)?
            .ok_or_else(|| format!("{} is missing at {at}", task.id))?;
        let record = RecordView::parse(RecordKind::Task, &task.path, &content)?;
        let current_identity = RecordView::parse_id_and_uid(RecordKind::Task, &task.content)?;
        let observed_identity = RecordView::parse_id_and_uid(RecordKind::Task, &content)?;
        if current_identity != observed_identity {
            return Err(format!("{} has a different identity at {at}", task.id));
        }
        Ok(record)
    }

    fn check(
        &self,
        task: &RecordView,
        candidate: &MergeOnMain,
        host: &impl Fn(&MergeOnMain) -> Result<ClosureChecks, String>,
    ) -> Result<Closure, String> {
        let oid = |value: &str| Oid::from_str(value).map_err(|error| error.to_string());
        let landing = oid(&candidate.commit)?;
        let witness = candidate
            .witness
            .as_deref()
            .map(oid)
            .transpose()?
            .unwrap_or(landing);
        if !self.index.brought_by(witness, landing) {
            return Err("the candidate did not bring the matched commit".into());
        }
        self.refuse_revert(landing)?;
        self.refuse_revert(witness)?;
        if reopened_since_landing(self.repo, landing, self.tip, task)? {
            return Err("the task reopened after this landing".into());
        }
        if witness != landing && reopened_since_landing(self.repo, witness, landing, task)? {
            return Err("the task reopened on the line after the matched commit".into());
        }
        let checks = host(candidate)?;
        let landed = self.record_at(landing, task)?;
        let land_commit = self
            .repo
            .find_commit(landing)
            .map_err(|error| error.to_string())?;
        let pr_head = checks
            .request
            .as_ref()
            .map(|request| oid(&request.head))
            .transpose()?;
        if checks
            .landing_green
            .as_ref()
            .map_err(Clone::clone)?
            .is_none()
        {
            let usable_request_check = pr_head
                .map(|head| self.same_tree(head, landing))
                .transpose()?
                .unwrap_or(false);
            if !usable_request_check {
                return Err(format!(
                    "the host shows no {} test at the landed result",
                    checks.check
                ));
            }
            checks
                .request
                .as_ref()
                .ok_or("the host did not identify the request")?
                .green
                .clone()?;
        }
        let work = self
            .repo
            .find_commit(witness)
            .map_err(|error| error.to_string())?;
        let parents = history::parents(self.repo, &work).map_err(|error| error.to_string())?;
        // An integration request covers the combined result. Its witness
        // still identifies the particular work the index selected.
        let source = if witness == landing {
            pr_head
                .or_else(|| parents.get(1).copied())
                .unwrap_or(witness)
        } else {
            parents.get(1).copied().unwrap_or(witness)
        };
        let reviewing = self.review(task, &landed, &checks, pr_head, source, landing)?;
        let reviewed = self.record_at(reviewing.0, task)?;
        let exact_head = match pr_head {
            Some(head) => Some(head),
            None if witness != landing => history::parents(self.repo, &land_commit)
                .map_err(|error| error.to_string())?
                .get(1)
                .copied(),
            None => None,
        };
        let exact_source = witness == landing || exact_head == Some(source);
        self.check_transport(&land_commit, source, exact_source, Some(&task.id))?;
        if let Some(head) = exact_head.filter(|head| *head != source) {
            self.check_transport(&land_commit, head, true, None)?;
        }
        let result = ClosureResult {
            landing: candidate.clone(),
            check: checks.check,
            reviewer: reviewing.1,
            criteria: Self::check_criteria(&reviewed, &landed, task)?,
        };
        Ok(if self.default_branch {
            Closure::Closed(result)
        } else {
            Closure::LandedOnLine(result)
        })
    }

    fn check_criteria(
        reviewed: &RecordView,
        landed: &RecordView,
        task: &RecordView,
    ) -> Result<ClosureCriteria, String> {
        let records = [reviewed, landed, task].map(RecordView::active_blocks);
        if records.iter().any(|blocks| blocks.len() > 1) {
            return Err("a record contains more than one active acceptance block".into());
        }
        let blocks = records
            .iter()
            .flatten()
            .map(|block| block.parsed.as_ref())
            .collect::<Result<Vec<_>, _>>()
            .map_err(ToString::to_string)?;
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
        Ok(criteria)
    }

    fn review(
        &self,
        task: &RecordView,
        landed: &RecordView,
        checks: &ClosureChecks,
        pr_head: Option<Oid>,
        source: Oid,
        landing: Oid,
    ) -> Result<(Oid, String), String> {
        if let (Some(request), Some(head)) = (&checks.request, pr_head) {
            if request.changes_requested {
                return Err(
                    "the request has changes requested or its reviews could not be read in full"
                        .into(),
                );
            }
            if let Some(approval) = request.approvals.iter().find(|approval| {
                Oid::from_str(&approval.commit).ok() == Some(head)
                    && !approval.reviewer.trim().is_empty()
            }) {
                return Ok((head, approval.reviewer.clone()));
            }
            if let Some(reviewer) = super::record_text::reviewer_naming_commit(
                &request.body,
                &request.reviews_heading,
                &head.to_string(),
            ) {
                return Ok((head, reviewer));
            }
        }
        for record in [landed, task] {
            let blocks = record.active_blocks();
            let [block] = blocks.as_slice() else {
                continue;
            };
            let block = block.parsed.as_ref().map_err(ToString::to_string)?;
            if block.verdict != "approved" {
                continue;
            }
            let reviewed = Oid::from_str(&block.reviewed).map_err(|error| error.to_string())?;
            self.refuse_revert(reviewed)?;
            let at_source = self.record_at(source, task)?;
            // The target is the line the landing went onto: a record that
            // stood there may not leave after the review unseen.
            let target = self
                .repo
                .find_commit(landing)
                .and_then(|commit| history::parent_id(self.repo, &commit, 0))
                .map_err(|error| error.to_string())?;
            let current = self.same_tree(reviewed, landing)?
                || (history::descendant_of(self.repo, source, reviewed)
                    .map_err(|error| error.to_string())?
                    && later_change(
                        self.repo,
                        &task.path,
                        &at_source.content,
                        reviewed,
                        source,
                        &[target],
                    )
                    .is_none());
            if reviewed == source || current {
                let author = block
                    .review
                    .split([',', ';'])
                    .next()
                    .unwrap_or_default()
                    .trim();
                if !author.is_empty() {
                    return Ok((reviewed, author.to_string()));
                }
            }
        }
        Err("no current review names the reviewed result; review the landed result again".into())
    }

    fn same_tree(&self, left: Oid, right: Oid) -> Result<bool, String> {
        let tree = |at| self.repo.find_commit(at).map(|commit| commit.tree_id());
        Ok(tree(left).map_err(|error| error.to_string())?
            == tree(right).map_err(|error| error.to_string())?)
    }

    fn check_transport(
        &self,
        landing: &git2::Commit<'_>,
        source: Oid,
        exact: bool,
        own_work_task: Option<&str>,
    ) -> Result<(), String> {
        let parent =
            history::parent_id(self.repo, landing, 0).map_err(|error| error.to_string())?;
        let base =
            history::merge_base(self.repo, source, parent).map_err(|error| error.to_string())?;
        if let Some(task_id) = own_work_task {
            if !super::own_work::task_head_changes_outside_records(
                self.repo,
                task_id,
                source,
                &[base],
            )
            .map_err(|error| error.to_string())?
            {
                return Err(
                    "the reviewed task change modifies only files under project-management/".into(),
                );
            }
        }
        let carries = if exact {
            carries_exact_reviewed_patch(self.repo, base, source, landing.id())
        } else {
            carries_reviewed_patch(self.repo, base, source, landing.id())
        }
        .map_err(|error| error.to_string())?;
        if !carries {
            return Err("the landing does not carry the reviewed task change".into());
        }
        let mut commits = history::revwalk(self.repo).map_err(|error| error.to_string())?;
        commits
            .push(source)
            .and_then(|()| commits.hide(base))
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

/// The result as a reader of the task should see it.
#[must_use]
pub fn describe(closure: &Closure) -> String {
    match closure {
        Closure::Unmerged => "no merge brought the reviewed task to the default branch".into(),
        Closure::Open(reason) => reason.clone(),
        Closure::LandedOnLine(result) | Closure::Closed(result) => {
            let label = if matches!(closure, Closure::Closed(_)) {
                "closed: merged in"
            } else {
                "landed on the line:"
            };
            let mut report = format!(
                "{label} {}, test {} green, reviewed by {}",
                result.landing.commit, result.check, result.reviewer
            );
            if !result.criteria.dropped.is_empty() {
                let _ = write!(report, ". Dropped: {}", result.criteria.dropped.join(", "));
            }
            if !result.criteria.unshown.is_empty() {
                let _ = write!(report, ". Unshown: {}", result.criteria.unshown.join(", "));
            }
            report
        }
    }
}

/// Report closure of open records against the default target.
///
/// # Errors
/// The repository, target or record inventory cannot be read.
pub fn pending_closures(root: &Path) -> Result<Vec<(String, Closure)>, String> {
    let repo = Repository::discover(root).map_err(|error| error.to_string())?;
    let reference = super::default_work_target_ref(root)
        .map_err(|error| error.to_string())?
        .ok_or("there is no default target to judge task closure")?;
    let tip = repo
        .revparse_single(&reference)
        .and_then(|object| object.peel_to_commit())
        .map(|commit| commit.id())
        .map_err(|error| format!("cannot read the default target: {error}"))?;
    let graph = Graph::from_worktree(root)?;
    let index = TaskClosures::new(&repo, tip, true);
    if let Some(reason) = index.index.incomplete() {
        return Err(reason.to_string());
    }
    let answers = RefCell::new(BTreeMap::new());
    let host = |candidate: &MergeOnMain| {
        answers
            .borrow_mut()
            .entry((candidate.commit.clone(), candidate.pr))
            .or_insert_with(|| closure_checks(root, &candidate.commit, candidate.pr))
            .clone()
    };
    let mut lines = BTreeMap::new();
    Ok(graph
        .records
        .values()
        .filter(|task| {
            task.kind == RecordKind::Task && matches!(task.status.as_str(), "todo" | "in_progress")
        })
        .filter_map(|task| {
            let mut result = index.assess(task, &host);
            if result == Closure::Unmerged {
                if let Some(line) = task
                    .integration_target
                    .as_deref()
                    .filter(|line| line.starts_with("integration/"))
                {
                    let line_tip = super::resolve_work_target_checked(root, Some(line))
                        .map_err(|error| error.to_string())
                        .and_then(|resolved| {
                            resolved.ok_or_else(|| format!("no target for {line}"))
                        })
                        .and_then(|resolved| {
                            repo.revparse_single(&resolved.target)
                                .and_then(|object| object.peel_to_commit())
                                .map(|commit| commit.id())
                                .map_err(|_| format!("cannot read {line}"))
                        });
                    result = match line_tip {
                        Ok(line_tip) if line_tip != tip => lines
                            .entry(line_tip)
                            .or_insert_with(|| TaskClosures::on_line(&repo, line_tip))
                            .assess(task, &host),
                        Ok(_) => Closure::Unmerged,
                        Err(error) => Closure::Open(error),
                    };
                }
            }
            (result != Closure::Unmerged).then(|| (task.id.clone(), result))
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::online::{ClosureApproval, ClosureRequest};

    const PATH: &str = "project-management/tasks/TSK-1834.md";
    const OPEN: &str =
        "---\nid: TSK-1834\nstatus: todo\n---\n\n## Acceptance Criteria\n\n- AC-1 (must) The update passes.\n";

    #[test]
    fn the_board_check_and_current_review_report_merged_work() {
        let dir = tempfile::tempdir().unwrap();
        let (repo, base) = crate::git::repo_with_tree(
            dir.path(),
            &[(PATH.as_bytes(), OPEN.as_bytes()), (b"file", b"before")],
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
                "fix(work): show closing (TSK-1834) (#1)",
                &reviewed.tree().unwrap(),
                &[&parent],
            )
            .unwrap();
        let record = RecordView::parse(RecordKind::Task, PATH, OPEN).unwrap();
        let mut checks = ClosureChecks {
            check: "codeflow gates".into(),
            landing_green: Ok(None),
            request: Some(ClosureRequest {
                head: head.to_string(),
                body: String::new(),
                reviews_heading: "Reviews".into(),
                green: Ok(()),
                approvals: vec![ClosureApproval {
                    commit: head.to_string(),
                    reviewer: "peer".into(),
                }],
                changes_requested: false,
            }),
        };
        let index = TaskClosures::new(&repo, landing, true);
        let expected =
            format!("closed: merged in {landing}, test codeflow gates green, reviewed by peer");
        assert_eq!(
            describe(&index.assess(&record, &|_| Ok(checks.clone()))),
            expected
        );
        assert!(matches!(
            TaskClosures::on_line(&repo, landing).assess(&record, &|_| Ok(checks.clone())),
            Closure::LandedOnLine(_)
        ));
        checks.landing_green = Err("the newest test failed".into());
        assert!(matches!(
            index.assess(&record, &|_| Ok(checks.clone())),
            Closure::Open(_)
        ));
        checks.landing_green = Ok(Some(()));
        let request = checks.request.as_mut().unwrap();
        request.approvals[0].commit = base.to_string();
        // The refusal names the way out: a new review of the landed result.
        assert!(matches!(
            index.assess(&record, &|_| Ok(checks.clone())),
            Closure::Open(reason) if reason.contains("review the landed result again")
        ));
        checks.request.as_mut().unwrap().body =
            format!("## Reviews\n\n```md\n| peer | {head} | approved |\n```\n");
        assert!(matches!(
            index.assess(&record, &|_| Ok(checks.clone())),
            Closure::Open(_)
        ));
        let request = checks.request.as_mut().unwrap();
        request.reviews_heading = "Review notes".into();
        request.body = format!(
            "## review notes\n\n| Reviewer | Scope | Verdict |\n| --- | --- | --- |\n| peer | {head} | approved |\n"
        );
        assert_eq!(
            describe(&index.assess(&record, &|_| Ok(checks.clone()))),
            expected
        );
        assert!(matches!(
            index.assess(&record, &|_| Err("the host did not answer".into())),
            Closure::Open(reason) if reason == "the host did not answer"
        ));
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
            TaskClosures::new(&repo, reverted, true).assess(&record, &|_| Ok(checks.clone())),
            Closure::Open(reason) if reason.contains("reverted")
        ));
    }

    #[test]
    fn tampered_squash_and_merge_landings_stay_open() {
        let dir = tempfile::tempdir().unwrap();
        let (repo, base) = crate::git::repo_with_tree(
            dir.path(),
            &[(PATH.as_bytes(), OPEN.as_bytes()), (b"file", b"before")],
        );
        let head = crate::git::add_commit(&repo, &[(b"file", b"reviewed")]);
        let reviewed = repo.find_commit(head).unwrap();
        let parent = repo.find_commit(base).unwrap();
        let sig = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
        let reviewed_tree = reviewed.tree().unwrap();
        let mut builder = repo.treebuilder(Some(&reviewed_tree)).unwrap();
        builder
            .insert("extra", repo.blob(b"unreviewed").unwrap(), 0o100_644)
            .unwrap();
        let tampered_tree = repo.find_tree(builder.write().unwrap()).unwrap();
        let record = RecordView::parse(RecordKind::Task, PATH, OPEN).unwrap();
        let checks = ClosureChecks {
            check: "codeflow gates".into(),
            landing_green: Ok(Some(())),
            request: Some(ClosureRequest {
                head: head.to_string(),
                body: String::new(),
                reviews_heading: "Reviews".into(),
                green: Ok(()),
                approvals: vec![ClosureApproval {
                    commit: head.to_string(),
                    reviewer: "peer".into(),
                }],
                changes_requested: false,
            }),
        };
        let expected_reason = "the landing does not carry the reviewed task change";

        let squash = repo
            .commit(
                None,
                &sig,
                &sig,
                "fix(work): show closing (TSK-1834) (#1)",
                &tampered_tree,
                &[&parent],
            )
            .unwrap();
        assert_eq!(
            TaskClosures::new(&repo, squash, true).assess(&record, &|_| Ok(checks.clone())),
            Closure::Open(expected_reason.into())
        );

        let merge = repo
            .commit(
                None,
                &sig,
                &sig,
                "Merge pull request #2 from owner/task/TSK-1834-work",
                &tampered_tree,
                &[&parent, &reviewed],
            )
            .unwrap();
        assert_eq!(
            TaskClosures::new(&repo, merge, true).assess(&record, &|_| Ok(checks.clone())),
            Closure::Open(expected_reason.into())
        );

        let clean_merge = repo
            .commit(
                None,
                &sig,
                &sig,
                "Merge pull request #3 from owner/task/TSK-1834-work",
                &reviewed_tree,
                &[&parent, &reviewed],
            )
            .unwrap();
        assert!(matches!(
            TaskClosures::new(&repo, clean_merge, true).assess(&record, &|_| Ok(checks.clone())),
            Closure::Closed(_)
        ));
    }

    #[test]
    fn unresolved_changes_requested_keeps_task_open_despite_another_approval() {
        let dir = tempfile::tempdir().unwrap();
        let (repo, base) = crate::git::repo_with_tree(
            dir.path(),
            &[(PATH.as_bytes(), OPEN.as_bytes()), (b"file", b"before")],
        );
        let c1 = crate::git::add_commit(&repo, &[(b"file", b"first")]);
        let c2 = crate::git::add_commit(&repo, &[(b"file", b"second")]);
        assert_ne!(c1, c2);
        let reviewed = repo.find_commit(c2).unwrap();
        let parent = repo.find_commit(base).unwrap();
        let sig = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
        let reviewed_tree = reviewed.tree().unwrap();
        let landing = repo
            .commit(
                None,
                &sig,
                &sig,
                "Merge pull request #4 from owner/task/TSK-1834-work",
                &reviewed_tree,
                &[&parent, &reviewed],
            )
            .unwrap();
        let record = RecordView::parse(RecordKind::Task, PATH, OPEN).unwrap();
        let blocked = ClosureChecks {
            check: "codeflow gates".into(),
            landing_green: Ok(Some(())),
            request: Some(ClosureRequest {
                head: c2.to_string(),
                body: String::new(),
                reviews_heading: "Reviews".into(),
                green: Ok(()),
                approvals: vec![ClosureApproval {
                    commit: c2.to_string(),
                    reviewer: "bob".into(),
                }],
                changes_requested: true,
            }),
        };
        assert_eq!(
            TaskClosures::new(&repo, landing, true).assess(&record, &|_| Ok(blocked.clone())),
            Closure::Open(
                "the request has changes requested or its reviews could not be read in full".into()
            )
        );
        let mut cleared = blocked;
        cleared.request.as_mut().unwrap().changes_requested = false;
        assert!(matches!(
            TaskClosures::new(&repo, landing, true).assess(&record, &|_| Ok(cleared.clone())),
            Closure::Closed(_)
        ));
    }

    #[test]
    fn check_transport_refuses_records_only_source_even_when_batch_head_is_exact() {
        let dir = tempfile::tempdir().unwrap();
        let (repo, base) = crate::git::repo_with_tree(
            dir.path(),
            &[(PATH.as_bytes(), OPEN.as_bytes()), (b"file", b"before")],
        );
        let sig = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
        let base_commit = repo.find_commit(base).unwrap();
        let base_tree = base_commit.tree().unwrap();

        // Task A source commit: changes only project-management/notes-a.md.
        let mut pm_builder = repo
            .treebuilder(Some(
                &base_tree
                    .get_name("project-management")
                    .unwrap()
                    .to_object(&repo)
                    .unwrap()
                    .peel_to_tree()
                    .unwrap(),
            ))
            .unwrap();
        pm_builder
            .insert("notes-a.md", repo.blob(b"notes only\n").unwrap(), 0o100_644)
            .unwrap();
        let pm_tree_oid = pm_builder.write().unwrap();
        let mut a_builder = repo.treebuilder(Some(&base_tree)).unwrap();
        a_builder
            .insert("project-management", pm_tree_oid, 0o040_000)
            .unwrap();
        let a_tree = repo.find_tree(a_builder.write().unwrap()).unwrap();
        let a_source = repo
            .commit(
                None,
                &sig,
                &sig,
                "docs(plan): notes",
                &a_tree,
                &[&base_commit],
            )
            .unwrap();

        // Batch head adds product file `file` alongside A's notes.
        let mut batch_builder = repo.treebuilder(Some(&a_tree)).unwrap();
        batch_builder
            .insert("file", repo.blob(b"from B").unwrap(), 0o100_644)
            .unwrap();
        let batch_tree = repo.find_tree(batch_builder.write().unwrap()).unwrap();
        let batch_head = repo
            .commit(
                None,
                &sig,
                &sig,
                "feat: batch head",
                &batch_tree,
                &[&repo.find_commit(a_source).unwrap()],
            )
            .unwrap();
        let landing = repo
            .commit(
                None,
                &sig,
                &sig,
                "Merge pull request #50 from owner/batch/ab",
                &batch_tree,
                &[&base_commit, &repo.find_commit(batch_head).unwrap()],
            )
            .unwrap();
        let land_commit = repo.find_commit(landing).unwrap();
        let closures = TaskClosures::new(&repo, landing, true);

        // The batch head itself passes the exact check.
        assert!(closures
            .check_transport(&land_commit, batch_head, true, None)
            .is_ok());
        // The task's own records-only source MUST still be refused!
        let err = closures
            .check_transport(&land_commit, a_source, false, Some("TSK-101"))
            .unwrap_err();
        assert!(
            err.contains("project-management"),
            "expected records-only refusal on task source, got: {err}"
        );
    }
}
