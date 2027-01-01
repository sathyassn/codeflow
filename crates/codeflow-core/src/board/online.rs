//! The online part of `codeflow board export` (ADR-0108 points 5, 6, 12).
//!
//! It asks the host, through the bounded `gh` route of `ceremony::host`,
//! for pull requests and checks, and adds what it finds to the task inputs
//! before `export::assemble` calculates any state, so host facts go through
//! the same rules as Git facts. The host may add a proof or show a
//! disagreement. It never removes a Git fact, and a host that cannot be
//! asked changes nothing but the `host` source, `main_test` and
//! `pull_requests`, which then carry `host_failed`.
//!
//! CHECK: `ceremony::host::gh` becomes `pub(crate)`; the GraphQL fields
//! are confirmed against the host when builds are free.

use std::collections::BTreeMap;
use std::path::Path;

use git2::Oid;
use serde::Deserialize;

use super::doc::{
    Approval, ApprovedBy, Fact, HostRead, HostedResult, PullRequest, Source, TestKind, TestResult,
    TestRun, Visibility,
};
use super::export::{known, missing, reason, Gathered, TaskInput};
use super::merge::{FoundBy, Lookup, MergeIndex};
use super::model::ReasonKey;

/// One pull request as the host reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostPr {
    pub number: u64,
    pub head_branch: String,
    pub head_commit: String,
    pub draft: bool,
    pub merged: bool,
    /// The merge commit, for a merged pull request.
    pub merge_commit: Option<String>,
    /// The commit of the newest approving review.
    pub approved_commit: Option<String>,
    /// When that review was submitted.
    pub approved_at: Option<String>,
    /// The result of the project's full test check on the head commit,
    /// when the project names one and the head has it.
    pub head_checks: Option<TestResult>,
    /// When that check finished, when the host says.
    pub head_checks_at: Option<String>,
    /// Why the result of that check is not known, when it is not: the
    /// newest attempt or its producer cannot be told.
    pub head_checks_unknown: Option<String>,
    /// When the pull request was opened.
    pub created_at: Option<String>,
    /// Open pull requests: when the newest commit that is not a merge came
    /// in, by the host's push record; `Err` says why the host gives none.
    pub last_fix_at: Result<String, String>,
}

/// What the host answered.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostAnswer {
    pub host: String,
    /// `owner/name`.
    pub repository: String,
    pub pull_requests: Vec<HostPr>,
    /// The project's full test check on the `main` commit read, with a link
    /// to the commit.
    pub main_checks: Option<(TestResult, String)>,
    /// Why the result of that check on `main` is not known, when it is not.
    pub main_checks_unknown: Option<String>,
    /// The name of the check the project names as its full test
    /// (`board.full_test_check` in `.codeflow/project.toml`). `None`: the
    /// project names none, so no hosted check counts as a full test.
    pub full_test_check: Option<String>,
}

/// Where a project names its hosted full test check.
pub const FULL_TEST_CHECK_SETTING: &str = "board.full_test_check in .codeflow/project.toml";

/// The check the project names as its full test, from
/// `.codeflow/project.toml` `[board] full_test_check`.
///
/// # Errors
/// When the settings cannot be read or parsed, or the value is not text.
pub fn full_test_check(repo_root: &Path) -> Result<Option<String>, String> {
    let Some(settings) = crate::hooks::policy::read_project_toml(repo_root)? else {
        return Ok(None);
    };
    match settings
        .get("board")
        .and_then(|board| board.get("full_test_check"))
    {
        None => Ok(None),
        Some(toml::Value::String(name)) if !name.trim().is_empty() => Ok(Some(name.clone())),
        Some(_) => Err(format!(
            "{FULL_TEST_CHECK_SETTING} must be the name of a check"
        )),
    }
}

/// Where a project names the producer of its full test check.
pub const FULL_TEST_PRODUCER_SETTING: &str = "board.full_test_producer in .codeflow/project.toml";

/// The app or account that produces the full test check, such as
/// `github-actions`, from `.codeflow/project.toml` `[board]
/// full_test_producer`. `None`: any one producer, while only one gives a
/// check of that name.
///
/// # Errors
/// When the settings cannot be read or parsed, or the value is not text.
pub fn full_test_producer(repo_root: &Path) -> Result<Option<String>, String> {
    let Some(settings) = crate::hooks::policy::read_project_toml(repo_root)? else {
        return Ok(None);
    };
    match settings
        .get("board")
        .and_then(|board| board.get("full_test_producer"))
    {
        None => Ok(None),
        Some(toml::Value::String(name)) if !name.trim().is_empty() => Ok(Some(name.clone())),
        Some(_) => Err(format!(
            "{FULL_TEST_PRODUCER_SETTING} must be the name of an app or account"
        )),
    }
}

/// Where host data comes from. The CLI uses `GhBoardHost`; tests supply
/// their own, so no test needs a network.
pub trait BoardHost {
    /// # Errors
    /// Why the host could not be asked or did not answer.
    fn read(&self, repo_root: &Path, main_commit: Option<&str>) -> Result<HostAnswer, String>;
}

/// What the online pass gives `assemble`.
pub struct Applied {
    pub read: Option<HostRead>,
    pub source: Source,
    pub main_test: Fact<HostedResult>,
    pub pull_requests: Fact<Vec<PullRequest>>,
}

/// Pages read at most: 50 pages of 100 pull requests.
const MAX_PAGES: usize = 50;

#[derive(Deserialize)]
struct Page<T> {
    data: Option<T>,
}
#[derive(Deserialize)]
struct PrData {
    repository: Option<PrRepo>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PrRepo {
    name_with_owner: String,
    pull_requests: Connection,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Connection {
    nodes: Vec<PrNode>,
    page_info: PageInfo,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PrNode {
    number: u64,
    head_ref_name: String,
    head_ref_oid: String,
    is_draft: bool,
    merged: bool,
    created_at: Option<String>,
    merge_commit: Option<OidNode>,
    latest_reviews: Reviews,
    commits: Nodes<CommitNode>,
}
#[derive(Deserialize)]
struct OidNode {
    oid: String,
}
#[derive(Deserialize)]
struct Nodes<T> {
    nodes: Vec<T>,
}
/// Each reviewer's current review of a request, and how many there are.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Reviews {
    #[serde(default)]
    total_count: Option<usize>,
    nodes: Vec<ReviewNode>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewNode {
    state: String,
    commit: Option<OidNode>,
    #[serde(default)]
    submitted_at: Option<String>,
    #[serde(default)]
    author: Option<Creator>,
}

impl Reviews {
    /// Whether every review was read; a missing count is not complete.
    fn complete(&self) -> bool {
        self.total_count == Some(self.nodes.len())
    }

    /// Whether a reviewer still wants changes, or one not read may.
    /// `latestReviews` returns each reviewer's current state on the request; an
    /// unresolved `CHANGES_REQUESTED` on an earlier commit still blocks on the
    /// host until that reviewer approves or the review is dismissed.
    fn changes_requested(&self) -> bool {
        !self.complete()
            || self
                .nodes
                .iter()
                .any(|review| review.state == "CHANGES_REQUESTED")
    }

    /// The commit and time of the newest approving review that names a
    /// commit; `None` while changes are requested.
    fn approval(&self) -> Option<(String, Option<String>)> {
        if self.changes_requested() {
            return None;
        }
        self.nodes
            .iter()
            .filter(|review| review.state == "APPROVED")
            .filter_map(|review| {
                let commit = review.commit.as_ref()?;
                Some((commit.oid.clone(), review.submitted_at.clone()))
            })
            .next_back()
    }
}
#[derive(Deserialize)]
struct CommitNode {
    commit: RollupHolder,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RollupHolder {
    status_check_rollup: Option<Rollup>,
    #[serde(default)]
    commit_url: Option<String>,
}
#[derive(Deserialize)]
struct Rollup {
    #[serde(default)]
    contexts: Option<Contexts>,
}
/// The checks of a commit: the newest 100, and how many there are.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Contexts {
    #[serde(default)]
    total_count: Option<u64>,
    nodes: Vec<CheckContext>,
}
#[derive(Deserialize)]
struct CheckSuite {
    #[serde(default)]
    app: Option<App>,
}
#[derive(Deserialize)]
struct App {
    slug: String,
}
#[derive(Deserialize)]
struct Creator {
    login: String,
}
/// A check run has `name`, `conclusion` and `completedAt` (null while
/// running); a commit status has `context`, `state` and `createdAt`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CheckContext {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    conclusion: Option<String>,
    #[serde(default)]
    completed_at: Option<String>,
    #[serde(default)]
    context: Option<String>,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    created_at: Option<String>,
    /// When a check run started; a repeat starts later.
    #[serde(default)]
    started_at: Option<String>,
    /// The app that produced a check run.
    #[serde(default)]
    check_suite: Option<CheckSuite>,
    /// The account that set a commit status.
    #[serde(default)]
    creator: Option<Creator>,
}

impl CheckContext {
    /// The app or account that produced the check.
    fn producer(&self) -> Option<&str> {
        self.check_suite
            .as_ref()
            .and_then(|suite| suite.app.as_ref())
            .map(|app| app.slug.as_str())
            .or_else(|| self.creator.as_ref().map(|creator| creator.login.as_str()))
    }

    /// When this attempt began: a check run's start, a status's time.
    fn began(&self) -> Option<&str> {
        self.started_at.as_deref().or(self.created_at.as_deref())
    }

    fn result(&self) -> TestResult {
        match (self.conclusion.as_deref(), self.state.as_deref()) {
            (Some("SUCCESS"), _) | (None, Some("SUCCESS")) => TestResult::Passed,
            (
                Some("FAILURE" | "TIMED_OUT" | "CANCELLED" | "ACTION_REQUIRED" | "STARTUP_FAILURE"),
                _,
            )
            | (None, Some("FAILURE" | "ERROR")) => TestResult::Failed,
            _ => TestResult::Incomplete,
        }
    }
}

/// The project's full test check on one commit.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Named {
    /// The commit has no check of that name from that producer.
    Absent,
    /// The newest attempt: its result, and when it ended.
    Found(TestResult, Option<String>),
    /// Which attempt counts cannot be told, with the reason.
    Unknown(String),
}

/// The check called `name` in `found`, from `producer` when the project
/// names one. Only that check counts; the rollup of all checks does not.
/// Of several attempts the newest by start time counts, so an old success
/// never hides a failed or waiting repeat. Unknown when the list of checks
/// is cut off, when no producer is named and two produce the name, or when
/// the newest attempt cannot be told. A check that is running, skipped or
/// neutral is not a result yet.
fn named_check(found: &Rollup, name: &str, producer: Option<&str>) -> Named {
    let Some(contexts) = found.contexts.as_ref() else {
        return Named::Absent;
    };
    let listed = u64::try_from(contexts.nodes.len()).unwrap_or(u64::MAX);
    if contexts.total_count.is_none_or(|total| total > listed) {
        return Named::Unknown(format!(
            "the host lists {listed} checks of the commit, not all of them, so the newest {name} is not known"
        ));
    }
    let attempts: Vec<&CheckContext> = contexts
        .nodes
        .iter()
        .filter(|check| {
            check.name.as_deref() == Some(name) || check.context.as_deref() == Some(name)
        })
        .filter(|check| producer.is_none_or(|wanted| check.producer() == Some(wanted)))
        .collect();
    if attempts.is_empty() {
        return Named::Absent;
    }
    let mut producers: Vec<Option<&str>> = attempts.iter().map(|check| check.producer()).collect();
    producers.sort_unstable();
    producers.dedup();
    if producers.len() > 1 || producers[0].is_none() {
        return Named::Unknown(format!(
            "more than one producer, or one the host does not name, gives a check called {name}; name the producer in board.full_test_producer in .codeflow/project.toml"
        ));
    }
    if attempts.iter().any(|check| check.began().is_none()) {
        return Named::Unknown(format!(
            "an attempt of {name} has no start time, so the newest is not known"
        ));
    }
    // UTC times written `YYYY-MM-DDTHH:MM:SSZ` sort as text.
    let newest = attempts.iter().map(|check| check.began()).max().flatten();
    let latest: Vec<&&CheckContext> = attempts
        .iter()
        .filter(|check| check.began() == newest)
        .collect();
    let results: Vec<TestResult> = latest.iter().map(|check| check.result()).collect();
    if results.iter().any(|result| *result != results[0]) {
        return Named::Unknown(format!(
            "two attempts of {name} began at the same time with different results"
        ));
    }
    let check = latest[0];
    let at = check
        .completed_at
        .clone()
        .or_else(|| check.created_at.clone());
    Named::Found(results[0], at)
}

#[derive(Deserialize)]
struct FixData {
    repository: Option<FixRepo>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FixRepo {
    pull_request: Option<FixPr>,
}
#[derive(Deserialize)]
struct FixPr {
    commits: Nodes<FixCommitNode>,
}
#[derive(Deserialize)]
struct FixCommitNode {
    commit: FixCommit,
}
#[derive(Deserialize)]
struct FixCommit {
    oid: String,
    parents: Count,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Count {
    total_count: u64,
}
/// One entry of the host's repository activity (`GET
/// /repos/{owner}/{repo}/activity`).
#[derive(Deserialize)]
struct Activity {
    after: String,
    timestamp: String,
}
#[derive(Deserialize)]
struct MainData {
    repository: Option<MainRepo>,
}
#[derive(Deserialize)]
struct MainRepo {
    object: Option<RollupHolder>,
}

const PR_QUERY: &str = "query($owner: String!, $name: String!, $after: String) { repository(owner: $owner, name: $name) { nameWithOwner pullRequests(first: 100, after: $after, states: [OPEN, MERGED], orderBy: {field: CREATED_AT, direction: ASC}) { nodes { number headRefName headRefOid isDraft merged createdAt mergeCommit { oid } latestReviews(first: 20) { totalCount nodes { state commit { oid } submittedAt } } commits(last: 1) { nodes { commit { statusCheckRollup { state contexts(last: 100) { totalCount nodes { ... on CheckRun { name conclusion startedAt completedAt checkSuite { app { slug } } } ... on StatusContext { context state createdAt creator { login } } } } } } } } } pageInfo { hasNextPage endCursor } } } }";

/// The newest 100 commits of one pull request, with their parent counts.
const FIX_QUERY: &str = "query($owner: String!, $name: String!, $number: Int!) { repository(owner: $owner, name: $name) { pullRequest(number: $number) { commits(last: 100) { nodes { commit { oid parents { totalCount } } } } } } }";

/// When the newest commit of `pr` that is not a merge came in: the oldest
/// push to its head branch whose new tip is that commit or a later one of
/// the pull request, and never before the pull request was opened. The
/// push time comes from the host's activity list, because a commit's own
/// time can be older than its push.
///
/// CHECK in the build: `/activity` lists pushes to branches of this
/// repository only, so a pull request from a fork gives `Err`; and how far
/// back the list reaches (it is paged at 100 here).
fn last_fix_at(repo_root: &Path, pr: &HostPr) -> Result<String, String> {
    let number = pr.number.to_string();
    let text = graphql_with(repo_root, FIX_QUERY, &[("number", &number)], true)?;
    let page: Page<FixData> = parse_answer(&text)?;
    let commits: Vec<FixCommit> = page
        .data
        .and_then(|d| d.repository)
        .and_then(|r| r.pull_request)
        .map(|p| p.commits.nodes.into_iter().map(|n| n.commit).collect())
        .unwrap_or_default();
    let Some(fix) = commits.iter().rposition(|c| c.parents.total_count == 1) else {
        return Err(format!(
            "pull request #{} has no commit that is not a merge among its newest 100",
            pr.number
        ));
    };
    let path = format!(
        "repos/{{owner}}/{{repo}}/activity?ref={}&activity_type=push&per_page=100",
        query_encode(&format!("refs/heads/{}", pr.head_branch))
    );
    let text = ask_gh(repo_root, &["api", &path])?;
    let pushes: Vec<Activity> = parse_answer(&text)?;
    let position = |oid: &str| commits.iter().position(|c| c.oid == oid);
    let fix_pushed_at = pushes
        .iter()
        .filter(|push| position(&push.after).is_some_and(|at| at >= fix))
        .map(|push| push.timestamp.clone())
        .min()
        .ok_or_else(|| {
            format!(
                "the host lists no push to {} that brought {}",
                pr.head_branch, commits[fix].oid
            )
        })?;
    Ok(match &pr.created_at {
        Some(opened) if *opened > fix_pushed_at => opened.clone(),
        _ => fix_pushed_at,
    })
}

/// Percent-encode a query value; letters, digits and `-._~/` stay.
fn query_encode(text: &str) -> String {
    text.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
                char::from(b).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

const MAIN_QUERY: &str = "query($owner: String!, $name: String!, $oid: GitObjectID!) { repository(owner: $owner, name: $name) { object(oid: $oid) { ... on Commit { statusCheckRollup { state contexts(last: 100) { totalCount nodes { ... on CheckRun { name conclusion startedAt completedAt checkSuite { app { slug } } } ... on StatusContext { context state createdAt creator { login } } } } } commitUrl } } } }";

/// Commit and reviewer named by an approving host review.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClosureApproval {
    pub commit: String,
    pub reviewer: String,
}

/// The host's answer for the request that carried a landing.
#[derive(Debug, Clone)]
pub struct ClosureRequest {
    pub head: String,
    pub body: String,
    pub reviews_heading: String,
    pub green: Result<(), String>,
    pub approvals: Vec<ClosureApproval>,
    pub changes_requested: bool,
}

/// The check results whose interpretation matches the work board.
#[derive(Debug, Clone)]
pub struct ClosureChecks {
    pub check: String,
    pub landing_green: Result<Option<()>, String>,
    pub request: Option<ClosureRequest>,
}

#[derive(Deserialize)]
struct ClosureData {
    repository: Option<ClosureRepo>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClosureRepo {
    pull_request: Option<ClosurePr>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClosurePr {
    merged: bool,
    merge_commit: Option<OidNode>,
    head_ref_oid: String,
    body: String,
    latest_reviews: Reviews,
    commits: Nodes<ClosureCommitNode>,
}

#[derive(Deserialize)]
struct ClosureCommitNode {
    commit: ClosureCommit,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClosureCommit {
    oid: String,
    status_check_rollup: Option<Rollup>,
}

const CLOSURE_PR_QUERY: &str = "query($owner: String!, $name: String!, $number: Int!) { repository(owner: $owner, name: $name) { pullRequest(number: $number) { merged mergeCommit { oid } headRefOid body latestReviews(first: 100) { totalCount nodes { state commit { oid } author { login } } } commits(last: 1) { nodes { commit { oid statusCheckRollup { contexts(last: 100) { totalCount nodes { ... on CheckRun { name conclusion startedAt completedAt checkSuite { app { slug } } } ... on StatusContext { context state createdAt creator { login } } } } } } } } } } }";

/// Read the check on the landing and, when known, the request that carried it.
///
/// # Errors
/// The project names no check or the host cannot answer.
pub fn closure_checks(
    root: &Path,
    landing: &str,
    request: Option<u64>,
) -> Result<ClosureChecks, String> {
    let check = full_test_check(root)?.ok_or_else(|| {
        format!("the project does not name a hosted test in {FULL_TEST_CHECK_SETTING}")
    })?;
    let producer = full_test_producer(root)?;
    let verdict =
        |rollup: Option<&Rollup>| closure_test_status(rollup, &check, producer.as_deref());
    let landed: Page<MainData> = parse_answer(&graphql(root, MAIN_QUERY, &[("oid", landing)])?)?;
    let object = landed
        .data
        .and_then(|data| data.repository)
        .and_then(|repo| repo.object);
    let landing_green = verdict(
        object
            .as_ref()
            .and_then(|commit| commit.status_check_rollup.as_ref()),
    );
    let request = if let Some(number) = request {
        let answer: Page<ClosureData> = parse_answer(&graphql_with(
            root,
            CLOSURE_PR_QUERY,
            &[("number", &number.to_string())],
            true,
        )?)?;
        let (policy, _) = crate::hooks::policy::Policy::load_effective(root)?;
        let reviews_heading =
            crate::hooks::adoption::mapped_sections(&policy.git, &["Reviews".to_string()])
                .remove(0);
        carrying_request(answer, number, landing)?.map(|pr| {
            let green = verdict(
                pr.commits
                    .nodes
                    .first()
                    .filter(|node| node.commit.oid == pr.head_ref_oid)
                    .and_then(|node| node.commit.status_check_rollup.as_ref()),
            )
            .and_then(|answer| {
                answer.ok_or_else(|| format!("the host shows no {check} test at the request head"))
            });
            closure_request_from_pr(pr, reviews_heading, green)
        })
    } else {
        None
    };
    Ok(ClosureChecks {
        check,
        landing_green,
        request,
    })
}

/// The request `number` when it carried `landing`; `None` when the host
/// answers that it did not.
///
/// # Errors
/// The answer does not hold the request, or the commit it was merged as.
fn carrying_request(
    answer: Page<ClosureData>,
    number: u64,
    landing: &str,
) -> Result<Option<ClosurePr>, String> {
    let pr = answer
        .data
        .and_then(|data| data.repository)
        .and_then(|repo| repo.pull_request)
        .ok_or_else(|| {
            format!("the host gave no answer about pull request #{number}, so its reviews are not known")
        })?;
    if !pr.merged {
        return Ok(None);
    }
    let merged_as = pr.merge_commit.as_ref().ok_or_else(|| {
        format!("the host does not say as which commit pull request #{number} was merged")
    })?;
    Ok((merged_as.oid == landing).then_some(pr))
}

fn closure_request_from_pr(
    pr: ClosurePr,
    reviews_heading: String,
    green: Result<(), String>,
) -> ClosureRequest {
    let changes_requested = pr.latest_reviews.changes_requested();
    let approvals = if pr.latest_reviews.complete() {
        pr.latest_reviews
            .nodes
            .into_iter()
            .filter(|review| review.state == "APPROVED")
            .filter_map(|review| {
                Some(ClosureApproval {
                    commit: review.commit?.oid,
                    reviewer: review.author?.login,
                })
            })
            .collect()
    } else {
        Vec::new()
    };
    ClosureRequest {
        head: pr.head_ref_oid,
        body: pr.body,
        reviews_heading,
        green,
        approvals,
        changes_requested,
    }
}

fn closure_test_status(
    rollup: Option<&Rollup>,
    check: &str,
    producer: Option<&str>,
) -> Result<Option<()>, String> {
    match rollup.map_or(Named::Absent, |rollup| named_check(rollup, check, producer)) {
        Named::Found(TestResult::Passed, _) => Ok(Some(())),
        Named::Found(TestResult::Failed, _) => Err(format!("the newest {check} test failed")),
        Named::Found(TestResult::Incomplete, _) => {
            Err(format!("the newest {check} test is incomplete"))
        }
        Named::Absent => Ok(None),
        Named::Unknown(reason) => Err(reason),
    }
}

/// The sentence the board shows for a host call that failed. The board
/// never shows what `gh` printed: that text can carry an address, an
/// account or a token hint, and it changes between `gh` versions.
const HOST_CALL_FAILED: &str = "the host could not be asked through gh";
/// The sentence for a host answer that is not the expected JSON.
const HOST_ANSWER_UNREADABLE: &str = "the host answer cannot be read";

/// Ask the host through `gh`, with a fixed sentence for any failure. An
/// answer longer than [`super::FILE_LIMIT`] is not read: it is a failure.
fn ask_gh(repo_root: &Path, args: &[&str]) -> Result<String, String> {
    crate::ceremony::host::gh_at_most(repo_root, args, super::FILE_LIMIT)
        .map_err(|_| HOST_CALL_FAILED.to_string())
}

/// Read a host answer, with a fixed sentence when it is not the expected
/// JSON; the parser's message can quote the answer.
fn parse_answer<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, String> {
    serde_json::from_str(text).map_err(|_| HOST_ANSWER_UNREADABLE.to_string())
}

fn graphql(repo_root: &Path, query: &str, vars: &[(&str, &str)]) -> Result<String, String> {
    graphql_with(repo_root, query, vars, false)
}

/// `typed`: pass the variables with `-F`, so `gh` sends a number as a
/// number (`Int!` arguments). Strings go with `-f`, so a cursor or object
/// id made only of digits stays a string.
fn graphql_with(
    repo_root: &Path,
    query: &str,
    vars: &[(&str, &str)],
    typed: bool,
) -> Result<String, String> {
    let mut args = vec![
        "api".to_string(),
        "graphql".to_string(),
        "-F".to_string(),
        "owner={owner}".to_string(),
        "-F".to_string(),
        "name={repo}".to_string(),
        "-f".to_string(),
        format!("query={query}"),
    ];
    for (key, value) in vars {
        args.push(if typed { "-F" } else { "-f" }.to_string());
        args.push(format!("{key}={value}"));
    }
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    ask_gh(repo_root, &refs)
}

/// The host through the `gh` on `PATH`.
pub struct GhBoardHost;

impl BoardHost for GhBoardHost {
    fn read(&self, repo_root: &Path, main_commit: Option<&str>) -> Result<HostAnswer, String> {
        let check_name = full_test_check(repo_root)?;
        let producer = full_test_producer(repo_root)?;
        let mut answer = HostAnswer {
            host: "github.com".to_string(),
            full_test_check: check_name.clone(),
            ..HostAnswer::default()
        };
        let named = |rollup: Option<&Rollup>| match (rollup, check_name.as_deref()) {
            (Some(rollup), Some(name)) => named_check(rollup, name, producer.as_deref()),
            _ => Named::Absent,
        };
        let mut after: Option<String> = None;
        let mut complete = false;
        for _ in 0..MAX_PAGES {
            let vars: Vec<(&str, &str)> =
                after.as_deref().map(|c| ("after", c)).into_iter().collect();
            let text = graphql(repo_root, PR_QUERY, &vars)?;
            let page: Page<PrData> = parse_answer(&text)?;
            let repo = page
                .data
                .and_then(|d| d.repository)
                .ok_or("the host answer has no repository")?;
            answer.repository = repo.name_with_owner;
            for node in repo.pull_requests.nodes {
                let approval = node.latest_reviews.approval();
                let checks = named(
                    node.commits
                        .nodes
                        .first()
                        .and_then(|c| c.commit.status_check_rollup.as_ref()),
                );
                let (head_checks, head_checks_at, head_checks_unknown) = match checks {
                    Named::Absent => (None, None, None),
                    Named::Found(result, at) => (Some(result), at, None),
                    Named::Unknown(why) => (None, None, Some(why)),
                };
                answer.pull_requests.push(HostPr {
                    number: node.number,
                    head_branch: node.head_ref_name,
                    head_commit: node.head_ref_oid,
                    draft: node.is_draft,
                    merged: node.merged,
                    merge_commit: node.merge_commit.map(|c| c.oid),
                    approved_at: approval.as_ref().and_then(|(_, at)| at.clone()),
                    approved_commit: approval.map(|(commit, _)| commit),
                    head_checks,
                    head_checks_at,
                    head_checks_unknown,
                    created_at: node.created_at,
                    last_fix_at: Err("not read for a merged pull request".to_string()),
                });
            }
            if !repo.pull_requests.page_info.has_next_page {
                complete = true;
                break;
            }
            after = repo.pull_requests.page_info.end_cursor;
            if after.is_none() {
                break;
            }
        }
        if !complete {
            // A partial list could hide the merge that proves a task, so it
            // is refused whole, never used in part (fail closed).
            return Err(format!(
                "the list of pull requests did not end within {MAX_PAGES} pages"
            ));
        }
        answer.pull_requests.sort_by_key(|pr| pr.number);
        // Two more reads for each open pull request. A failure gives that
        // pull request's `last_fix_at` its reason; the rest stands.
        for pr in answer.pull_requests.iter_mut().filter(|pr| !pr.merged) {
            pr.last_fix_at = last_fix_at(repo_root, pr);
        }
        if let Some(oid) = main_commit {
            let text = graphql(repo_root, MAIN_QUERY, &[("oid", oid)])?;
            let page: Page<MainData> = parse_answer(&text)?;
            let object = page.data.and_then(|d| d.repository).and_then(|r| r.object);
            if let Some(object) = object {
                match named(object.status_check_rollup.as_ref()) {
                    Named::Absent => {}
                    Named::Found(result, _) => {
                        answer.main_checks = Some((result, object.commit_url.unwrap_or_default()));
                    }
                    Named::Unknown(why) => answer.main_checks_unknown = Some(why),
                }
            }
        }
        Ok(answer)
    }
}

/// Ask the host and add its answer to `gathered`. Never fails: a host that
/// cannot be asked is reported in what this returns.
pub fn read_and_apply(
    host: &dyn BoardHost,
    repo_root: &Path,
    gathered: &mut Gathered,
    now: &str,
) -> Applied {
    let main_commit = gathered.main.as_ref().map(|(_, tip, _)| tip.to_string());
    match host.read(repo_root, main_commit.as_deref()) {
        Ok(answer) => {
            let index = gathered.index.as_ref().map(|index| (&gathered.repo, index));
            apply_to_tasks(&answer, index, &mut gathered.tasks);
            applied(&answer, main_commit.as_deref(), now)
        }
        Err(why) => failed(&why),
    }
}

/// A pull request field this version does not read (TSK-1831).
fn later<T>() -> Fact<T> {
    missing(
        ReasonKey::NotSupportedByVersion,
        super::doc::LATER_FIELD,
        None,
        None,
    )
}

fn host_failed<T>(why: &str) -> Fact<T> {
    missing(
        ReasonKey::HostFailed,
        why.to_string(),
        Some("host"),
        Some(Visibility::Host),
    )
}

fn failed(why: &str) -> Applied {
    Applied {
        read: None,
        source: Source {
            id: "host".into(),
            read: false,
            visibility: Visibility::Host,
            missing: Some(reason(ReasonKey::HostFailed, why.to_string())),
        },
        main_test: host_failed(why),
        pull_requests: host_failed(why),
    }
}

/// A time the host gives, or `null` with `no_time` and why.
fn host_time(time: Option<String>, why: impl Into<String>) -> Fact<String> {
    match time {
        Some(time) => known(time, "host", Visibility::Host),
        None => missing(ReasonKey::NoTime, why, Some("host"), Some(Visibility::Host)),
    }
}

fn applied(answer: &HostAnswer, main_commit: Option<&str>, now: &str) -> Applied {
    let open: Vec<PullRequest> = answer
        .pull_requests
        .iter()
        .filter(|pr| !pr.merged)
        .map(|pr| PullRequest {
            number: pr.number,
            head_branch: pr.head_branch.clone(),
            head_commit: pr.head_commit.clone(),
            draft: pr.draft,
            task: super::merge::task_of_branch(&pr.head_branch),
            last_fix_at: host_time(
                pr.last_fix_at.clone().ok(),
                pr.last_fix_at.clone().err().unwrap_or_default(),
            ),
            base_branch: later(),
            mergeable: later(),
            required_checks: later(),
            approved_commit: later(),
        })
        .collect();
    let main_test = match (main_commit, &answer.main_checks) {
        (Some(commit), Some((result, url))) => known(
            HostedResult {
                commit: commit.to_string(),
                result: *result,
                url: url.clone(),
            },
            "host",
            Visibility::Host,
        ),
        (Some(_), None) if answer.main_checks_unknown.is_some() => missing(
            ReasonKey::NoFullTest,
            answer.main_checks_unknown.clone().unwrap_or_default(),
            Some("host"),
            Some(Visibility::Host),
        ),
        (Some(_), None) if answer.full_test_check.is_none() => missing(
            ReasonKey::NoFullTest,
            format!("the project names no full test check ({FULL_TEST_CHECK_SETTING})"),
            Some("host"),
            Some(Visibility::Host),
        ),
        (Some(commit), None) => missing(
            ReasonKey::NoFullTest,
            format!(
                "the host reports no check {} for main at {commit}",
                answer.full_test_check.as_deref().unwrap_or_default()
            ),
            Some("host"),
            Some(Visibility::Host),
        ),
        (None, _) => missing(
            ReasonKey::NoMerge,
            "no main branch here",
            Some("host"),
            Some(Visibility::Host),
        ),
    };
    Applied {
        read: Some(HostRead {
            host: answer.host.clone(),
            repository: answer.repository.clone(),
            read_at: now.to_string(),
        }),
        source: Source {
            id: "host".into(),
            read: true,
            visibility: Visibility::Host,
            missing: None,
        },
        main_test,
        pull_requests: known(open, "host", Visibility::Host),
    }
}

/// Add the host's facts to each task. Pure over its inputs, so the rules
/// are tested without a host.
///
/// - Merge: a task without a Git proof is `done` by `host_pr` when a merged
///   pull request whose head branch names it has its merge commit on the
///   first-parent history of `main` here. A merge commit the local `main`
///   does not hold makes `not_found` into `unknown`: the clone is behind.
///   A merge commit that changes only records proves no work, as offline
///   (`records_merge`); one that cannot be read gives `unknown`.
/// - Approval of an open task: the approving review on the pull request of
///   its branch. When the record names another commit, the approval is a
///   disagreement (`approval_disagrees`), never one of the two.
/// - Approval of a task on `main`: the record's when it names one, else the
///   host's. A closed record often binds a later records commit, so the
///   two are not compared there.
/// - Full test: when no local run covers the branch head, the check rollup
///   of the pull request whose head is that commit, as `hosted_ci`.
pub fn apply_to_tasks(
    answer: &HostAnswer,
    index: Option<(&git2::Repository, &MergeIndex)>,
    tasks: &mut BTreeMap<String, TaskInput>,
) {
    let mut by_task: BTreeMap<String, Vec<&HostPr>> = BTreeMap::new();
    for pr in &answer.pull_requests {
        if let Some(task) = super::merge::task_of_branch(&pr.head_branch) {
            by_task.entry(task).or_default().push(pr);
        }
    }
    for (id, prs) in by_task {
        let Some(input) = tasks.get_mut(&id) else {
            continue;
        };
        apply_merge(&id, input, &prs, index);
        apply_approval(input, &prs);
        apply_full_test(input, &prs, answer.full_test_check.as_deref());
    }
}

fn apply_merge(
    task: &str,
    input: &mut TaskInput,
    prs: &[&HostPr],
    index: Option<(&git2::Repository, &MergeIndex)>,
) {
    if matches!(input.lookup, Lookup::Found(_)) {
        return;
    }
    let lookup_records_only = matches!(
        input.lookup,
        Lookup::NotProven {
            key: ReasonKey::RecordsMerge,
            ..
        }
    );
    let mut behind = None;
    for pr in prs.iter().filter(|pr| pr.merged) {
        let Some(commit) = pr.merge_commit.as_deref() else {
            continue;
        };
        let oid = Oid::from_str(commit).ok();
        // A merge that a later commit of main reverted proves nothing; the
        // lookup keeps its own answer.
        if oid.is_some_and(|oid| index.is_some_and(|(_, i)| i.reverted_by(oid).is_some())) {
            continue;
        }
        let landing = oid.and_then(|oid| {
            index.and_then(|(repo, i)| i.landing(oid, FoundBy::HostPr).map(|f| (repo, oid, f)))
        });
        match landing {
            Some((repo, oid, mut found)) => {
                // The same check of the work as offline: judge the task's own
                // branch tip (the merge's second parent) with the shared rule,
                // and never turn a `RecordsMerge` lookup back into `Found`.
                let own_work = repo.find_commit(oid).and_then(|commit| {
                    let parents = crate::workgraph::history::parents(repo, &commit)?;
                    match parents.as_slice() {
                        [] => crate::workgraph::own_work::task_head_changes_outside_records(
                            repo,
                            task,
                            oid,
                            &[],
                        ),
                        [first] => crate::workgraph::own_work::task_head_changes_outside_records(
                            repo,
                            task,
                            oid,
                            &[*first],
                        ),
                        [first, second] => {
                            crate::workgraph::own_work::task_head_changes_outside_records(
                                repo,
                                task,
                                *second,
                                &[*first],
                            )
                        }
                        _ => Ok(false),
                    }
                });
                match own_work {
                    Ok(true) if !lookup_records_only => {
                        found.pr = Some(pr.number);
                        input.lookup = Lookup::Found(found);
                        return;
                    }
                    Ok(true) => {}
                    Ok(false) => {
                        input.lookup = Lookup::NotProven {
                            key: ReasonKey::RecordsMerge,
                            detail: format!(
                                "host_pr at {oid} (pull request #{}) changes only files under project-management/, so it proves no work",
                                pr.number
                            ),
                        };
                    }
                    // A fixed reason: Git's message can hold a path
                    // outside the repository.
                    Err(error) => {
                        input.lookup = Lookup::Unknown(format!(
                            "the merge {oid} of pull request #{} could not be read: {}",
                            pr.number,
                            super::git_reason(&error)
                        ));
                        return;
                    }
                }
            }
            None => behind = Some((pr.number, commit.to_string())),
        }
    }
    // A merge main here does not hold may be the landing that proves the
    // work, so neither no merge nor a records-only or reverted merge stands
    // until it can be checked.
    if let Some((number, commit)) = behind {
        if matches!(input.lookup, Lookup::NotFound | Lookup::NotProven { .. }) {
            input.lookup = Lookup::Unknown(format!(
                "the host reports pull request #{number} merged at {commit}, which main here does not hold; fetch main"
            ));
        }
    }
}

/// The open pull request of the task's branch, else its newest open one.
fn open_pr<'a>(input: &TaskInput, prs: &[&'a HostPr]) -> Option<&'a HostPr> {
    let branch = input
        .head
        .as_ref()
        .ok()
        .and_then(|h| h.as_ref())
        .map(|(_, short, _)| short.as_str());
    let open = prs.iter().copied().filter(|pr| !pr.merged);
    match branch {
        Some(branch) => open
            .filter(|pr| pr.head_branch == branch)
            .max_by_key(|pr| pr.number),
        None => open.max_by_key(|pr| pr.number),
    }
}

fn apply_approval(input: &mut TaskInput, prs: &[&HostPr]) {
    let on_main = matches!(input.lookup, Lookup::Found(_));
    let approved = |pr: &HostPr| {
        pr.approved_commit
            .clone()
            .map(|commit| (commit, pr.approved_at.clone()))
    };
    let host = if on_main {
        prs.iter()
            .filter(|pr| pr.merged)
            .filter_map(|pr| approved(pr))
            .next_back()
    } else {
        open_pr(input, prs).and_then(approved)
    };
    let Some((host, at)) = host else { return };
    let host_approval = Approval {
        commit: host.clone(),
        by: ApprovedBy::HostReview,
        time: host_time(at, "the host gives no submit time for this review"),
    };
    // Only a merge found on main closes the question. The record's status
    // word never decides which approval stands: a record that says
    // complete without a merge is judged like an open task.
    input.approval = match (&input.reviewed, on_main) {
        (None, _) => Ok(Some(host_approval)),
        (Some(_), true) => return, // the work is on main; the record's binding stands
        (Some(record), false) if *record == host => Ok(Some(host_approval)),
        // Both cover the head (they differ only by the task's own record),
        // so they agree; the record's binding is kept.
        (Some(record), false)
            if input.head_equivalents.contains(record)
                && input.head_equivalents.contains(&host) =>
        {
            return;
        }
        (Some(record), false) => Err(format!(
            "the record names {record} as reviewed and the host's approving review names {host}"
        )),
    };
}

/// The hosted full test of the head: only the check the project names
/// (`check`), on the head commit itself. When the project names none, a
/// task with an open pull request at its head has an unknown full test.
fn apply_full_test(input: &mut TaskInput, prs: &[&HostPr], check: Option<&str>) {
    if input.full_test.is_some() {
        return; // a local full run of the head is read first
    }
    let Some(head) = input.head_oid().map(|oid| oid.to_string()) else {
        return;
    };
    let Some(pr) = open_pr(input, prs).filter(|pr| pr.head_commit == head) else {
        return;
    };
    let Some(check) = check else {
        input.full_test_unknown = Some((
            super::export::TestSource::Host,
            format!(
                "the project names no full test check ({FULL_TEST_CHECK_SETTING}), so the checks of pull request #{} do not count",
                pr.number
            ),
        ));
        return;
    };
    if let Some(why) = &pr.head_checks_unknown {
        input.full_test_unknown = Some((
            super::export::TestSource::Host,
            format!("pull request #{}: {why}", pr.number),
        ));
        return;
    }
    if let Some(result) = pr.head_checks {
        input.full_test = Some(TestRun {
            commit: head,
            kind: TestKind::HostedCi,
            result,
            run: format!("pull request #{} check {check}", pr.number),
            time: host_time(
                pr.head_checks_at.clone(),
                "the host gives no completion time for the full test check of the head",
            ),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::state::RecordStatus;

    fn input(id: &str, head: Option<(&str, &str)>, reviewed: Option<&str>) -> TaskInput {
        TaskInput {
            id: id.to_string(),
            title: String::new(),
            epic: None,
            depends_on: Vec::new(),
            record: RecordStatus::Todo,
            record_word: "todo".to_string(),
            blocker: None,
            source: format!("record:project-management/tasks/{id}.md@x"),
            head: Ok(head.map(|(branch, oid)| {
                (
                    format!("refs/heads/{branch}"),
                    branch.to_string(),
                    Oid::from_str(oid).unwrap(),
                )
            })),
            subject: None,
            closeout: None,
            head_equivalents: head
                .map(|(_, oid)| vec![oid.to_string()])
                .unwrap_or_default(),
            own_commits: true,
            record_at_head: None,
            reviewed: reviewed.map(str::to_string),
            approval: Ok(reviewed.map(|c| Approval {
                commit: c.to_string(),
                by: ApprovedBy::Record,
                time: missing(ReasonKey::NoTime, "fixture", None, None),
            })),
            full_test: None,
            full_test_unknown: None,
            readiness_unread: None,
            lookup: Lookup::NotFound,
            readiness: None,
            readiness_holds: false,
        }
    }

    const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    fn open(
        number: u64,
        branch: &str,
        head: &str,
        approved: Option<&str>,
        checks: Option<TestResult>,
    ) -> HostPr {
        HostPr {
            number,
            head_branch: branch.to_string(),
            head_commit: head.to_string(),
            draft: false,
            merged: false,
            merge_commit: None,
            approved_commit: approved.map(str::to_string),
            approved_at: approved.map(|_| "2026-12-26T10:00:00Z".to_string()),
            head_checks: checks,
            head_checks_at: checks.map(|_| "2026-12-26T11:00:00Z".to_string()),
            head_checks_unknown: None,
            created_at: Some("2026-12-26T09:00:00Z".to_string()),
            last_fix_at: Ok("2026-12-26T09:30:00Z".to_string()),
        }
    }

    #[test]
    fn host_times_reach_the_approval_the_full_test_and_the_open_pull_request() {
        let mut task = input("TSK-1", Some(("task/TSK-1-x", B)), None);
        let pr = open(7, "task/TSK-1-x", B, Some(B), Some(TestResult::Passed));
        apply_approval(&mut task, &[&pr]);
        apply_full_test(&mut task, &[&pr], Some("full"));
        let approval = task.approval.unwrap().unwrap();
        assert_eq!(approval.time.value.as_deref(), Some("2026-12-26T10:00:00Z"));
        assert_eq!(
            task.full_test.unwrap().time.value.as_deref(),
            Some("2026-12-26T11:00:00Z")
        );
        let answer = HostAnswer {
            pull_requests: vec![HostPr {
                last_fix_at: Err("the host lists no push to task/TSK-1-x".to_string()),
                ..pr
            }],
            ..HostAnswer::default()
        };
        let listed = applied(&answer, None, "2026-12-26T12:00:00Z")
            .pull_requests
            .value
            .unwrap();
        assert!(listed[0].last_fix_at.value.is_none());
        assert_eq!(
            listed[0].last_fix_at.missing.as_ref().unwrap().key,
            ReasonKey::NoTime
        );
        // The fields that come with TSK-1831 are null with a fixed reason.
        for later in [
            &listed[0].base_branch.missing,
            &listed[0].mergeable.missing,
            &listed[0].required_checks.missing,
            &listed[0].approved_commit.missing,
        ] {
            let reason = later.as_ref().unwrap();
            assert_eq!(reason.key, ReasonKey::NotSupportedByVersion);
            assert_eq!(reason.detail, crate::board::doc::LATER_FIELD);
        }
        assert!(listed[0].base_branch.value.is_none());
        assert!(listed[0].mergeable.value.is_none());
        assert!(listed[0].required_checks.value.is_none());
        assert!(listed[0].approved_commit.value.is_none());
    }

    #[test]
    fn a_host_approval_of_another_commit_than_the_record_is_a_disagreement() {
        let mut task = input("TSK-1", Some(("task/TSK-1-x", B)), Some(A));
        let pr = open(7, "task/TSK-1-x", B, Some(B), None);
        apply_approval(&mut task, &[&pr]);
        assert!(task.approval.is_err());
    }

    #[test]
    fn a_record_that_says_complete_does_not_settle_a_disagreement() {
        // Without a merge on main, the status word decides nothing.
        let mut task = input("TSK-1", Some(("task/TSK-1-x", B)), Some(A));
        task.record = RecordStatus::Complete;
        task.record_word = "complete".to_string();
        let pr = open(7, "task/TSK-1-x", B, Some(B), None);
        apply_approval(&mut task, &[&pr]);
        assert!(task.approval.is_err());
    }

    #[test]
    fn an_unreadable_host_answer_gives_a_fixed_sentence_and_never_its_text() {
        let answer = "<html>signed in as example-account</html>";
        let Err(error) = parse_answer::<Page<MainData>>(answer) else {
            panic!("a page that is not JSON was read");
        };
        assert_eq!(error, HOST_ANSWER_UNREADABLE);
        assert!(!error.contains("example-account"));
    }

    #[test]
    fn a_host_approval_fills_a_record_without_one() {
        let mut task = input("TSK-1", Some(("task/TSK-1-x", B)), None);
        let pr = open(7, "task/TSK-1-x", B, Some(B), None);
        apply_approval(&mut task, &[&pr]);
        assert_eq!(task.approval.unwrap().unwrap().by, ApprovedBy::HostReview);
    }

    #[test]
    fn hosted_checks_count_only_on_the_branch_head() {
        let mut task = input("TSK-1", Some(("task/TSK-1-x", B)), None);
        let moved = open(7, "task/TSK-1-x", A, None, Some(TestResult::Passed));
        apply_full_test(&mut task, &[&moved], Some("full"));
        assert!(task.full_test.is_none());
        let current = open(7, "task/TSK-1-x", B, None, Some(TestResult::Passed));
        apply_full_test(&mut task, &[&current], Some("full"));
        assert_eq!(task.full_test.unwrap().kind, TestKind::HostedCi);
    }

    #[test]
    fn without_a_named_full_test_check_the_hosted_test_is_unknown() {
        let mut task = input("TSK-1", Some(("task/TSK-1-x", B)), None);
        let current = open(7, "task/TSK-1-x", B, None, Some(TestResult::Passed));
        apply_full_test(&mut task, &[&current], None);
        assert!(task.full_test.is_none());
        let (_, why) = task.full_test_unknown.clone().unwrap();
        assert!(why.contains(FULL_TEST_CHECK_SETTING), "{why}");
        assert!(task.facts(None).full_test.is_err());
    }

    #[test]
    fn only_the_named_check_counts_and_not_the_rollup() {
        let rollup: Rollup = serde_json::from_str(
            r#"{"state":"SUCCESS","contexts":{"totalCount":4,"nodes":[
                {"name":"lint","conclusion":"SUCCESS","startedAt":"2026-12-26T09:50:00Z","completedAt":"2026-12-26T10:00:00Z","checkSuite":{"app":{"slug":"github-actions"}}},
                {"name":"full","conclusion":"FAILURE","startedAt":"2026-12-26T09:55:00Z","completedAt":"2026-12-26T10:05:00Z","checkSuite":{"app":{"slug":"github-actions"}}},
                {"context":"docs","state":"SUCCESS","createdAt":"2026-12-26T10:06:00Z","creator":{"login":"ci-bot"}},
                {"name":"slow","conclusion":null,"startedAt":"2026-12-26T10:07:00Z","completedAt":null,"checkSuite":{"app":{"slug":"github-actions"}}}
            ]}}"#,
        )
        .unwrap();
        assert_eq!(
            named_check(&rollup, "full", None),
            Named::Found(TestResult::Failed, Some("2026-12-26T10:05:00Z".to_string()))
        );
        assert_eq!(
            named_check(&rollup, "docs", None),
            Named::Found(TestResult::Passed, Some("2026-12-26T10:06:00Z".to_string()))
        );
        assert_eq!(
            named_check(&rollup, "slow", None),
            Named::Found(TestResult::Incomplete, None)
        );
        assert_eq!(named_check(&rollup, "absent", None), Named::Absent);
        assert_eq!(
            named_check(&rollup, "full", Some("other-app")),
            Named::Absent
        );
    }

    #[test]
    fn the_newest_attempt_of_the_named_check_counts_and_never_an_old_success() {
        let rollup = |extra: &str| -> Rollup {
            serde_json::from_str(&format!(
                r#"{{"contexts":{{"totalCount":2,"nodes":[
                    {{"name":"full","conclusion":"SUCCESS","startedAt":"2026-12-26T09:00:00Z","completedAt":"2026-12-26T09:30:00Z","checkSuite":{{"app":{{"slug":"github-actions"}}}}}},
                    {extra}
                ]}}}}"#
            ))
            .unwrap()
        };
        // A repeat that failed after an old success: failed.
        let failed = rollup(
            r#"{"name":"full","conclusion":"FAILURE","startedAt":"2026-12-26T10:00:00Z","completedAt":"2026-12-26T10:30:00Z","checkSuite":{"app":{"slug":"github-actions"}}}"#,
        );
        assert_eq!(
            named_check(&failed, "full", None),
            Named::Found(TestResult::Failed, Some("2026-12-26T10:30:00Z".to_string()))
        );
        // A repeat still waiting: no result yet.
        let waiting = rollup(
            r#"{"name":"full","conclusion":null,"startedAt":"2026-12-26T10:00:00Z","completedAt":null,"checkSuite":{"app":{"slug":"github-actions"}}}"#,
        );
        assert_eq!(
            named_check(&waiting, "full", None),
            Named::Found(TestResult::Incomplete, None)
        );
        // Another producer of the same name: unknown, unless the project
        // names the producer.
        let two = rollup(
            r#"{"name":"full","conclusion":"FAILURE","startedAt":"2026-12-26T08:00:00Z","completedAt":"2026-12-26T08:30:00Z","checkSuite":{"app":{"slug":"other-app"}}}"#,
        );
        assert!(matches!(named_check(&two, "full", None), Named::Unknown(_)));
        assert_eq!(
            named_check(&two, "full", Some("github-actions")),
            Named::Found(TestResult::Passed, Some("2026-12-26T09:30:00Z".to_string()))
        );
        // A list the host cut off may hide a newer attempt: unknown.
        let cut: Rollup = serde_json::from_str(
            r#"{"contexts":{"totalCount":150,"nodes":[
                {"name":"full","conclusion":"SUCCESS","startedAt":"2026-12-26T09:00:00Z","completedAt":"2026-12-26T09:30:00Z","checkSuite":{"app":{"slug":"github-actions"}}}
            ]}}"#,
        )
        .unwrap();
        assert!(matches!(named_check(&cut, "full", None), Named::Unknown(_)));
    }

    #[test]
    fn a_check_whose_newest_attempt_is_unknown_leaves_the_hosted_test_unknown() {
        let mut task = input("TSK-1", Some(("task/TSK-1-x", B)), None);
        let current = HostPr {
            head_checks: None,
            head_checks_at: None,
            head_checks_unknown: Some("more than one producer".to_string()),
            ..open(7, "task/TSK-1-x", B, None, None)
        };
        apply_full_test(&mut task, &[&current], Some("full"));
        assert!(task.full_test.is_none());
        assert!(task.facts(None).full_test.is_err());
    }

    #[test]
    fn a_merge_main_does_not_hold_makes_not_found_unknown() {
        let mut task = input("TSK-1", None, None);
        let merged = HostPr {
            merged: true,
            merge_commit: Some(A.to_string()),
            ..open(7, "task/TSK-1-x", B, None, None)
        };
        apply_merge("TSK-1", &mut task, &[&merged], None);
        assert!(matches!(task.lookup, Lookup::Unknown(_)));
    }

    #[test]
    fn a_host_that_cannot_be_asked_changes_only_the_host_facts() {
        let applied = failed("`gh` did not start");
        assert!(!applied.source.read);
        assert_eq!(
            applied.main_test.missing.unwrap().key,
            ReasonKey::HostFailed
        );
        assert_eq!(
            applied.pull_requests.missing.unwrap().key,
            ReasonKey::HostFailed
        );
    }

    /// The approval the board takes from the reviews `nodes` of a request.
    fn approval_of(total: &str, nodes: &str) -> Option<(String, Option<String>)> {
        let reviews: Reviews =
            serde_json::from_str(&format!(r#"{{{total} "nodes": [{nodes}]}}"#)).unwrap();
        reviews.approval()
    }

    const APPROVES: &str = r#"{"state": "APPROVED", "commit": {"oid": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}, "submittedAt": "2026-12-26T10:00:00Z"}"#;

    #[test]
    fn a_plain_host_approval_counts() {
        assert_eq!(
            approval_of(r#""totalCount": 1,"#, APPROVES),
            Some((A.to_string(), Some("2026-12-26T10:00:00Z".to_string())))
        );
    }

    #[test]
    fn a_host_approval_beside_requested_changes_does_not_count() {
        let wants = r#"{"state": "CHANGES_REQUESTED", "commit": null, "submittedAt": null}"#;
        for nodes in [
            format!("{wants}, {APPROVES}"),
            format!("{APPROVES}, {wants}"),
        ] {
            assert_eq!(approval_of(r#""totalCount": 2,"#, &nodes), None);
        }
    }

    #[test]
    fn a_host_approval_in_an_incomplete_list_of_reviews_does_not_count() {
        assert_eq!(approval_of(r#""totalCount": 21,"#, APPROVES), None);
        // A missing count is not complete, so the query has to ask for it.
        assert_eq!(approval_of("", APPROVES), None);
        assert!(PR_QUERY.contains("latestReviews(first: 20) { totalCount nodes"));
    }

    #[test]
    fn a_missing_answer_about_a_known_request_is_an_error() {
        let read = |text: &str| carrying_request(parse_answer(text).unwrap(), 7, A);
        let request = |merged: bool, commit: &str| {
            format!(
                r#"{{"data": {{"repository": {{"pullRequest": {{
                    "merged": {merged}, "mergeCommit": {commit}, "headRefOid": "{B}", "body": "",
                    "latestReviews": {{"totalCount": 0, "nodes": []}}, "commits": {{"nodes": []}}
                }}}}}}}}"#
            )
        };
        for missing in [
            r#"{"data": null, "errors": [{"message": "x"}]}"#.to_string(),
            r#"{"data": {"repository": null}}"#.to_string(),
            r#"{"data": {"repository": {"pullRequest": null}}}"#.to_string(),
            request(true, "null"),
        ] {
            let error = read(&missing).err().expect(&missing);
            assert!(error.contains("#7"), "{error}");
        }
        // The host answers, and the request did not carry this landing.
        assert!(read(&request(false, "null")).unwrap().is_none());
        let other = format!(r#"{{"oid": "{B}"}}"#);
        assert!(read(&request(true, &other)).unwrap().is_none());
        let landed = format!(r#"{{"oid": "{A}"}}"#);
        assert!(read(&request(true, &landed)).unwrap().is_some());
    }

    #[test]
    fn earlier_commit_changes_requested_still_counts_after_another_approval() {
        let c1 = "1111111111111111111111111111111111111111";
        let c2 = "2222222222222222222222222222222222222222";
        let pr: ClosurePr = serde_json::from_str(&format!(
            r#"{{
                "merged": true,
                "mergeCommit": {{"oid": "{c2}"}},
                "headRefOid": "{c2}",
                "body": "",
                "latestReviews": {{
                    "totalCount": 2,
                    "nodes": [
                        {{"state": "CHANGES_REQUESTED", "commit": {{"oid": "{c1}"}}, "author": {{"login": "alice"}}}},
                        {{"state": "APPROVED", "commit": {{"oid": "{c2}"}}, "author": {{"login": "bob"}}}}
                    ]
                }},
                "commits": {{"nodes": []}}
            }}"#
        ))
        .unwrap();
        let request = closure_request_from_pr(pr, "Reviews".into(), Ok(()));
        assert!(request.changes_requested);
        assert_eq!(
            request.approvals,
            vec![ClosureApproval {
                commit: c2.to_string(),
                reviewer: "bob".to_string(),
            }]
        );

        let cleared: ClosurePr = serde_json::from_str(&format!(
            r#"{{
                "merged": true,
                "mergeCommit": {{"oid": "{c2}"}},
                "headRefOid": "{c2}",
                "body": "",
                "latestReviews": {{
                    "totalCount": 2,
                    "nodes": [
                        {{"state": "APPROVED", "commit": {{"oid": "{c2}"}}, "author": {{"login": "alice"}}}},
                        {{"state": "APPROVED", "commit": {{"oid": "{c2}"}}, "author": {{"login": "bob"}}}}
                    ]
                }},
                "commits": {{"nodes": []}}
            }}"#
        ))
        .unwrap();
        let cleared_request = closure_request_from_pr(cleared, "Reviews".into(), Ok(()));
        assert!(!cleared_request.changes_requested);
    }
}
