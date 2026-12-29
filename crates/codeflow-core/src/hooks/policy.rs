//! Typed view of the `policy.json` `git` section (charter §6.1).
//!
//! One config read by several enforcement planes (D7) — but not every plane
//! reads every field; this struct is the shared schema, not a promise that all
//! of it is live everywhere. The git client hooks read the protected-branch set
//! and its protection levels, the commit-format / attribution / emoji /
//! policy-character / branch-naming rules, `secret_scan` (pre-commit), and
//! `test_gate_on_push` (pre-push); the Claude `git-guard` reads the same plus `pr_merge_to_protected`
//! and `hook_integrity`; remote protection reads the protected-branch set and its
//! force-push / delete / push intents; and CI reads `secret_scan_inline_allow`, `dep_audit` and
//! `security_review` (the umbrella gate for the `security-review` job) and,
//! through `codeflow ci`, the commit and branch rules. Every field is a default
//! the user may flip per repo. A genuinely absent optional policy file uses
//! charter defaults; an unreadable or malformed file refuses loading. The
//! [`policy_schema`](super::policy_schema) validator reports invalid keys,
//! and `codeflow policy explain` renders the complete schema.

use std::fmt;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::security::git::is_on_protected_branch;
use crate::security::SecurityPolicy;

/// Branch prefix for integration lines shared by policy and range checks.
pub const INTEGRATION_BRANCH_PREFIX: &str = "integration/";

/// Stands in for a checked-out branch whose name is not valid UTF-8 (issue
/// 79). A NUL cannot be in a reference name, so no real branch equals it, and
/// every branch rule treats it as protected: a name the guard cannot match
/// against a glob is refused, never allowed or read as detached.
pub const NON_UTF8_BRANCH: &str = "\0not-valid-utf8";

/// The status checks a protected branch requires when the policy names
/// none: the job `name:` values of the shipped `codeflow-ci.yml`, the
/// default of [`GitPolicy::required_checks`].
pub const DEFAULT_REQUIRED_CHECKS: &[&str] = &[
    "codeflow gates",
    "secret scan",
    "security review",
    "commit standards",
];

/// The words a generated branch name leaves out unless a project sets its own
/// list, the default of [`GitPolicy::branch_name_omit_words`].
///
/// These are what the Claude Code sandbox was probed to refuse among names a
/// slug can form (2026-11-03): any file name holding `secret` or
/// `credentials`. `credential`, `token`, `password` and `key` stayed readable.
/// Other harnesses differ, which is why this is a default and not a rule.
pub const DEFAULT_BRANCH_NAME_OMIT_WORDS: &[&str] = &["secret", "credentials"];

/// Enforcement level for a policy rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PolicyLevel {
    /// Violations stop the operation.
    Block,
    /// Violations are reported but the operation proceeds.
    Warn,
    /// The operation is explicitly permitted.
    Allow,
    /// The check is not run at all.
    Off,
}

impl PolicyLevel {
    /// `true` when the rule produces a violation (block or warn).
    #[must_use]
    pub fn is_active(self) -> bool {
        matches!(self, Self::Block | Self::Warn)
    }

    /// Whether this is `warn`, the default of a level written only when
    /// it differs.
    #[must_use]
    pub fn is_warn(&self) -> bool {
        *self == Self::Warn
    }

    /// The lower of two levels, in the order block, warn, allow, off.
    #[must_use]
    pub fn lower(self, other: Self) -> Self {
        let rank = |level: Self| match level {
            Self::Block => 3,
            Self::Warn => 2,
            Self::Allow => 1,
            Self::Off => 0,
        };
        if rank(other) < rank(self) {
            other
        } else {
            self
        }
    }
}

impl fmt::Display for PolicyLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Block => f.write_str("block"),
            Self::Warn => f.write_str("warn"),
            Self::Allow => f.write_str("allow"),
            Self::Off => f.write_str("off"),
        }
    }
}

/// Which engine the commit-time secret scan runs beside the built-in
/// patterns (TSK-412).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SecretScanEngine {
    /// The built-in patterns only.
    Builtin,
    /// The built-in patterns, then the gitleaks binary the managed CI scan
    /// pins (`hooks::gitleaks`).
    Gitleaks,
}

/// Whether the managed CI secret scan accepts inline allows on held commits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SecretScanInlineAllow {
    /// Accept only on commits the trusted commit already holds.
    Trusted,
    /// Report inline allows on every scanned commit.
    Never,
}

/// One trusted automation profile (SPC-013 R-82): the bot actors or app ids
/// it trusts, the branch pattern its pull requests use, and content for the
/// PR sections its bot body omits (heading to content).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AutomationProfile {
    pub name: String,
    pub actors: Vec<String>,
    pub branch_pattern: String,
    #[serde(default)]
    pub sections: std::collections::BTreeMap<String, String>,
    /// The unit name the profile supplies as the pull request's `Task:`
    /// line when the bot body has none; a bot never names a task record.
    #[serde(default)]
    pub task: Option<String>,
}

impl AutomationProfile {
    /// `true` when `actor` is one of the profile's actors and `branch`
    /// matches its pattern. The actor `unknown` (a local run, a fork pull
    /// request, or no actor passed) never matches.
    #[must_use]
    pub fn matches(&self, actor: &str, branch: &str) -> bool {
        actor != UNKNOWN_ACTOR
            && !actor.is_empty()
            && self.actors.iter().any(|a| a == actor)
            && self.branch_matches(branch)
    }

    /// `true` when `branch` matches the profile's glob pattern.
    #[must_use]
    pub fn branch_matches(&self, branch: &str) -> bool {
        glob::Pattern::new(&self.branch_pattern).is_ok_and(|p| p.matches(branch))
    }
}

/// The actor `codeflow ci` reports when no trusted actor was passed.
pub const UNKNOWN_ACTOR: &str = "unknown";

/// The four states of a kept brownfield PR template (SPC-013 R-84).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MappingState {
    /// Found and proposed; no operator decision yet.
    Diagnosed,
    /// The operator accepted the heading mapping.
    Accepted,
    /// The operator refused it; the missing headings go into the template.
    Refused,
    /// The project sets its own section list in policy.
    Custom,
}

impl MappingState {
    /// The state as the policy file writes it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Diagnosed => "diagnosed",
            Self::Accepted => "accepted",
            Self::Refused => "refused",
            Self::Custom => "custom",
        }
    }
}

impl fmt::Display for MappingState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// `git.pr_section_mapping`: the state, the proposed or accepted heading
/// mapping (required heading to the template's heading), and the decision
/// date (`none` while diagnosed).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrSectionMapping {
    pub state: MappingState,
    #[serde(default)]
    pub headings: std::collections::BTreeMap<String, String>,
    #[serde(default = "decided_none")]
    pub decided: String,
}

fn decided_none() -> String {
    "none".to_string()
}

/// The value of the policy key `key` within its declared bounds
/// ([`super::limits`]). Zero, a negative or fractional number, a value too
/// large to hold and a non-number refuse at load with the key named, so
/// nothing wraps or panics later (TSK-1301).
fn declared_limit<'de, D>(key: &str, deserializer: D) -> Result<u64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    let limit = super::limits::for_key(key)
        .ok_or_else(|| serde::de::Error::custom(format!("{key} has no declared limit")))?;
    value
        .as_u64()
        .filter(|number| *number >= limit.min && limit.max.is_none_or(|max| *number <= max))
        .ok_or_else(|| {
            serde::de::Error::custom(format!(
                "invalid value {value} for {key}; expected {}",
                super::limits::bounds_text(limit)
            ))
        })
}

fn remote_query_timeout_seconds<'de, D>(deserializer: D) -> Result<u64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    declared_limit(crate::git::remote_query::TIMEOUT_KEY, deserializer)
}

fn remote_query_attempts<'de, D>(deserializer: D) -> Result<u64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    declared_limit(crate::git::remote_query::ATTEMPTS_KEY, deserializer)
}

fn remote_fetch_timeout_seconds<'de, D>(deserializer: D) -> Result<u64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    declared_limit(crate::git::remote_query::FETCH_TIMEOUT_KEY, deserializer)
}

/// Branches an agent never pushes, whatever
/// [`GitPolicy::agent_push_refused_branches`] holds (TSK-1479 AC-15). The
/// default branch the policy was read at joins them.
pub const AGENT_PUSH_FLOOR: [&str; 2] = ["main", "master"];

/// The built-in [`GitPolicy::agent_push_refused_branches`]: the integration
/// lines.
#[must_use]
pub fn default_agent_push_refused_branches() -> Vec<String> {
    vec!["integration".to_string(), "integration/*".to_string()]
}

/// `git.agent_push_refused_branches` as written, or the default when the
/// value is not an array of non-empty strings without a space or control
/// character, which Git refuses in a branch name (other characters, Unicode
/// spaces included, are kept as Git keeps them): a value the guards cannot
/// read refuses at least what the default refuses, and never stops the rest
/// of the policy loading.
fn agent_push_refused_branches<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    let read = value.as_array().and_then(|entries| {
        entries
            .iter()
            .map(|entry| {
                entry
                    .as_str()
                    .filter(|name| {
                        !name.is_empty() && !name.chars().any(|c| c == ' ' || c.is_control())
                    })
                    .map(str::to_string)
            })
            .collect::<Option<Vec<_>>>()
    });
    Ok(read.unwrap_or_else(default_agent_push_refused_branches))
}

/// `git.agent_remote_urls` as written, or an empty list when the value is
/// not an array of non-empty strings: a value the guards cannot read admits
/// no remote (TSK-1479 AC-5), and never stops the rest of the policy
/// loading.
fn agent_remote_urls<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    let read = value.as_array().and_then(|entries| {
        entries
            .iter()
            .map(|entry| {
                entry
                    .as_str()
                    .filter(|url| !url.is_empty())
                    .map(str::to_string)
            })
            .collect::<Option<Vec<_>>>()
    });
    Ok(read.unwrap_or_default())
}

/// The `git` section of `.codeflow/policy.json` (charter §6.1, verbatim
/// schema). Defaults carry the v1 strictness decision (D16).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GitPolicy {
    /// Protected branch names or glob patterns (e.g. `release/*`),
    /// read by ALL enforcement planes.
    pub protected_branches: Vec<String>,
    pub commit_to_protected: PolicyLevel,
    pub push_to_protected: PolicyLevel,
    pub force_push_protected: PolicyLevel,
    pub force_push_unprotected: PolicyLevel,
    pub delete_protected: PolicyLevel,
    pub hard_reset_protected: PolicyLevel,
    /// A merge commit landing on a protected branch (the git layer's
    /// `pre-merge-commit` stage and git-guard's `git merge`/`git cherry-pick`
    /// interception). Agents land protected merges only via PR or
    /// `codeflow integrate`; a human may override the git layer with
    /// [`HUMAN_OVERRIDE_ENV`](super::HUMAN_OVERRIDE_ENV).
    pub merge_to_protected: PolicyLevel,
    /// A `gh pr merge` whose base branch is protected (git-guard only). A
    /// human merges via the GitHub UI or their own terminal; agents do not.
    pub pr_merge_to_protected: PolicyLevel,
    /// Branch names or `*` patterns an agent never pushes (TSK-1479 AC-15),
    /// matched as [`protected_branches`](GitPolicy::protected_branches) is
    /// matched. git-guard and exec-guard refuse an agent push that updates
    /// or deletes a match, in any push form and whatever credential Git
    /// uses; the git hooks do not read it, so the operator's own pushes are
    /// unaffected. Default `["integration", "integration/*"]`; an empty
    /// list lets agents push lines where the credential allows.
    /// [`AGENT_PUSH_FLOOR`] and the default branch the policy was read at
    /// are refused whatever the list holds. A value that is not an array of
    /// non-empty strings without a space or control character reads as the
    /// default.
    #[serde(deserialize_with = "agent_push_refused_branches")]
    pub agent_push_refused_branches: Vec<String>,
    /// The `origin` URLs for which the guards admit the GitHub CLI
    /// credential helper on an agent fetch or push (TSK-1479 AC-5). Only
    /// the value in the landed policy at the remote's default branch
    /// counts, and `origin`'s configured URL must equal one entry byte for
    /// byte. Default empty, which admits no remote; a value that is not an
    /// array of non-empty strings reads as empty.
    #[serde(deserialize_with = "agent_remote_urls")]
    pub agent_remote_urls: Vec<String>,
    /// The default branch this policy was read at, when it was read at a
    /// remote's default branch ([`super::landed_policy`]); `None` for a
    /// policy read anywhere else. Not a policy key: never read from or
    /// written to the file. The agent push floor includes it.
    #[serde(skip)]
    pub landed_default_branch: Option<String>,
    /// Whether the policy file holds a `commit_body` key. Not a policy key:
    /// [`Policy::parse`] sets it, and nothing writes it to the file. Read by
    /// [`commit_footer_level`](GitPolicy::commit_footer_level); `false`
    /// keeps the stricter level there.
    #[serde(skip)]
    pub commit_body_set: bool,
    /// Whether the file explicitly sets the subject format level.
    #[serde(skip)]
    pub commit_format_set: bool,
    /// Whether the file explicitly sets the length level.
    #[serde(skip)]
    pub commit_length_set: bool,
    /// Any local update of a protected branch ref that did not come from the
    /// remote — the harness-agnostic backstop enforced by git's
    /// `reference-transaction` hook (ADR-0007). Catches what classic client
    /// hooks miss: fast-forward merges, `reset --hard`, and `branch -D` on a
    /// protected branch. A move to (or behind) the remote-tracking head is a
    /// legitimate sync and is allowed; the integrate token and human override
    /// pass. Deletion is governed by `delete_protected`.
    pub local_ref_protection: PolicyLevel,
    /// Integrity of the enforcement plane itself (git-guard only, ADR-0009):
    /// attempts to disarm or tamper with the hooks and their policy — hook-path
    /// manipulation (`git config core.hooksPath`, `git -c core.hooksPath=…`,
    /// `git --config-env=core.hooksPath=<VAR>`, `--unset core.hooksPath`,
    /// `GIT_CONFIG_*` env injection), hook-skip env prefixes (`GIT_SKIP_HOOKS=`,
    /// `HUSKY=0`), and Bash writes/removes targeting the hook shims
    /// (`.git/hooks`, `.codeflow/git-hooks`) or the integrity files
    /// (`.codeflow/policy.json`, `.codeflow/project.toml`). A floor-raise for
    /// honest agents, not a boundary: the Write tool bypasses it and remote+CI
    /// stay the hard line (charter D19). Suspended only in the
    /// pre-first-commit bootstrap window.
    pub hook_integrity: PolicyLevel,
    /// The branch the root checkout holds: the repository's main working
    /// tree, where no task work happens. Empty (the default) means the
    /// repository's default branch. Change it only for an umbrella
    /// repository whose root is a working checkout; the convention is
    /// [`WORKSPACE_ROOT_BRANCH`](crate::root_checkout::WORKSPACE_ROOT_BRANCH),
    /// which `codeflow init --workspace` sets.
    pub root_branch: String,
    /// A commit at the root checkout on any branch other than
    /// [`root_branch`](GitPolicy::root_branch). Level; default `block`.
    /// git-guard applies the level to agents; the git hooks apply it when a
    /// harness marker is set and warn otherwise, so a human at their own
    /// terminal is never stopped. Suspended in the bootstrap window.
    pub root_checkout_commits: PolicyLevel,
    /// Folders where linked worktrees may live: a path relative to the root
    /// checkout, an absolute path, `~/...`, or `$CODEX_HOME/...` or
    /// `$GROK_HOME/...`. The default covers `.worktrees` and the folders the
    /// harnesses manage; `doctor` reports a linked worktree outside them.
    pub worktree_locations: Vec<String>,
    /// Additional remotes whose branches count as advisory work claims.
    /// Origin and the target's fetch remote always count. Empty by default.
    pub claim_remotes: Vec<String>,
    /// Words a generated branch name leaves out, because a sandbox can refuse
    /// to read a ref file with such a word in its name. A project sets the
    /// list its own harness needs; an empty list keeps every word.
    pub branch_name_omit_words: Vec<String>,
    /// Days since a line sync before orient suggests syncing; zero disables it.
    pub line_sync_interval: u32,
    /// Seconds one `git ls-remote` attempt may take when the pre-push hook,
    /// `codeflow ci`, `task status` or the id sync asks a destination what
    /// it holds (TSK-1301). An integer of at least 1 with no policy ceiling;
    /// default [`DEFAULT_TIMEOUT_SECONDS`](crate::git::remote_query::DEFAULT_TIMEOUT_SECONDS).
    /// Read from the default branch's committed policy, never a pushed head.
    #[serde(deserialize_with = "remote_query_timeout_seconds")]
    pub remote_query_timeout_seconds: u64,
    /// How many attempts a timed-out `git ls-remote` gets, the first
    /// included (TSK-1301). An integer of at least 1 with no policy
    /// ceiling; default [`DEFAULT_ATTEMPTS`](crate::git::remote_query::DEFAULT_ATTEMPTS).
    #[serde(deserialize_with = "remote_query_attempts")]
    pub remote_query_attempts: u64,
    /// Seconds a fetch of the objects a judge needs may take (TSK-1301):
    /// the destination's default-branch tip or a target this clone lacks.
    /// An integer of at least 1 with no policy ceiling; default
    /// [`DEFAULT_FETCH_TIMEOUT_SECONDS`](crate::git::remote_query::DEFAULT_FETCH_TIMEOUT_SECONDS).
    #[serde(deserialize_with = "remote_fetch_timeout_seconds")]
    pub remote_fetch_timeout_seconds: u64,
    /// The status check names a protected branch requires before merging,
    /// on a branch that is up to date with its base (`codeflow remote
    /// protect`, `codeflow doctor --check remote-perimeter`). Default
    /// [`DEFAULT_REQUIRED_CHECKS`], the shipped CI job names. The shipped
    /// policy file does not list it, so an older binary never meets the key.
    pub required_checks: Vec<String>,
    pub commit_format: PolicyLevel,
    /// The level of the two title lengths, `commit_desc_max_len` and
    /// `commit_subject_max_len` (ADR-0020, note of 2026-12-23). Level
    /// (off/warn/allow/block); default `warn`: a long title is noted and the
    /// commit goes on, while the type stays under `commit_format`. It is
    /// never stricter than a `commit_format` the file sets; read it through
    /// [`GitPolicy::commit_length_level`]. The shipped policy file does not
    /// list it, so an older binary never meets the key.
    pub commit_length: PolicyLevel,
    pub commit_types: Vec<String>,
    /// Max length of the commit *description* — the text after `type(scope): `.
    /// Integer characters; default 50 (the restored v1 subject budget, ADR-0020).
    /// Judged at the `commit_length` level.
    pub commit_desc_max_len: u32,
    /// Max length of the whole subject line (git's 72-column wrap). Integer
    /// characters; default 72 (ADR-0020). Judged at the `commit_length` level.
    pub commit_subject_max_len: u32,
    /// Whether the commit-body shape is enforced (ADR-0020). Level
    /// (off/warn/allow/block); default `warn`. When active, the body is only
    /// `- ` bullets (≤ `commit_body_max_bullets`, each ≤ `commit_body_bullet_max_len`
    /// chars), blank lines, an optional `BREAKING CHANGE:` footer, and any opted-in
    /// footer trailers; a prose paragraph, numbered list, or story is a finding.
    /// Auto-generated subjects (merge/revert/fixup/squash) are exempt.
    pub commit_body: PolicyLevel,
    /// Max number of `- ` bullets allowed in a commit body. Integer; default 3
    /// (ADR-0020).
    pub commit_body_max_bullets: u32,
    /// Max length of a single commit-body bullet line, including the `- ` marker.
    /// Integer characters; default 72 (ADR-0020).
    pub commit_body_bullet_max_len: u32,
    /// Reviewed 40-lowercase-hex commit SHAs exempt from the `git.commit_body`
    /// check when evaluated as already-committed history (pre-push and
    /// `codeflow ci`). Default empty (absent from serialized defaults).
    ///
    /// Read from the policy authority (the destination's default branch tip in
    /// pre-push and CI), never from a pushed head, so a branch cannot exempt
    /// its own commits. Never applies to pending new commits at `commit-msg`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commit_body_exempt_commits: Vec<String>,
    /// Extra footer-trailer tokens ALLOWED (optional) in the body beyond the
    /// always-allowed `BREAKING CHANGE:` footer (ADR-0020 footer/ticket
    /// amendment). Default empty — the strict baseline is bullets plus
    /// `BREAKING CHANGE:` only, so an agent cannot fill a default-allowed trailer
    /// slot with noise; a project opts a trailer in deliberately (e.g.
    /// `Signed-off-by` for DCO). A footer line `<Token>: <value>` (or
    /// `<Token> #<value>` for an issue ref) whose `<Token>` is here — matched
    /// exactly, case-sensitively — is a sanctioned footer, not a blocked prose
    /// line. Enforced under `commit_body`.
    pub commit_footer_tokens: Vec<String>,
    /// Footer-trailer tokens that MUST appear in every non-exempt commit (e.g.
    /// `["Signed-off-by"]` for DCO). Default empty. A required token is implicitly
    /// allowed (no need to also list it in
    /// [`commit_footer_tokens`](GitPolicy::commit_footer_tokens)); a commit
    /// missing one is a finding at
    /// [`commit_footer_level`](GitPolicy::commit_footer_level).
    pub commit_required_footers: Vec<String>,
    /// Ticket-reference footer tokens the project recognizes (e.g.
    /// `["Refs", "Closes"]`). Default empty = the ticket feature is off and a
    /// `Refs:` line is NOT auto-allowed (it blocks unless added to
    /// [`commit_footer_tokens`](GitPolicy::commit_footer_tokens)). Non-empty =
    /// ticket trailers with these tokens
    /// are allowed in the footer; whether one is *required* is
    /// [`commit_ticket_required`](GitPolicy::commit_ticket_required).
    pub commit_ticket_keys: Vec<String>,
    /// Whether a matching ticket-reference trailer is REQUIRED (ADR-0020). Default
    /// `off` — ticket trailers are allowed-but-optional (a present one passes, an
    /// absent one is fine). `warn`/`block` require at least one matching trailer;
    /// a commit without one warns or blocks. Only meaningful when
    /// [`commit_ticket_keys`](GitPolicy::commit_ticket_keys) is non-empty.
    /// Merge/revert/fixup/squash exempt.
    pub commit_ticket_required: PolicyLevel,
    /// Regex a ticket trailer's value must match. String; default empty = no
    /// format check. When set, a present ticket trailer whose value does not match
    /// is a malformed reference and blocks; when a ticket is required, the present
    /// one must match. At enforcement time an unparseable pattern degrades to no
    /// format check (fail-open, matching the glob convention) — which is why the
    /// strict validator ([`policy_schema`](super::policy_schema)) rejects it
    /// loudly first.
    pub commit_ticket_pattern: String,
    /// Path globs (the `glob` crate's syntax) naming the repo's declared
    /// contract surfaces (ADR-0020). When non-empty, a commit-msg WARN fires if a
    /// staged file matches one of these globs and the message carries no breaking
    /// marker (`type!:` or a `BREAKING CHANGE:` footer) — a nudge to confirm the
    /// change is not breaking, never a block (breaking-ness is semantic and
    /// unprovable). Shipped default empty: consumers declare their own surfaces.
    pub breaking_watch_paths: Vec<String>,
    pub ai_attribution: PolicyLevel,
    pub commit_emoji: PolicyLevel,
    /// The policy characters of ADR-0067, U+2013 (en dash) and U+2014 (em
    /// dash), in new text: commit subjects and bodies (commit-msg hook), PR
    /// bodies, and lines a `codeflow ci` range adds under the written-content
    /// trees. Level (off/warn/allow/block); default `warn`, a writing
    /// guideline that review and evaluation judge (this repository sets
    /// `block`). Existing bytes are grandfathered: `codeflow ci` judges added
    /// lines, never the tree, and skips a file whose bytes are exactly the
    /// whole-file managed asset the running binary ships for that path.
    pub policy_characters: PolicyLevel,
    /// Structure of the PR/MR body — the section check `codeflow ci` runs when
    /// a PR body is provided (`--pr-body`, `--pr-body-file`, or
    /// `CODEFLOW_PR_BODY`). Level (off/warn/allow/block); default `warn`.
    /// Governs both section lists below; the always-warn template-remnant
    /// scan rides along. A missing body is a finding at this level on PR
    /// events; local/push runs without a body skip.
    pub pr_sections: PolicyLevel,
    /// Generic release declaration syntax, consistency and breaking commit floor.
    /// Defaults to warn; off/allow disables this independent check.
    pub pr_release_impact: PolicyLevel,
    /// The shape of the PR body's Summary section, which `codeflow ci`
    /// checks on a provided body: one prose paragraph that anchors the
    /// reader, then a list or table, then at most one closing paragraph
    /// (ADR-0071, notes of 2026-10-03 and 2026-12-23). Level
    /// (off/warn/allow/block); default `warn`, independent of `pr_sections`.
    /// It judges block shape, never a word or sentence count. Runs at most at
    /// `warn` while a kept PR template is diagnosed, and a trusted automation
    /// profile skips it.
    pub pr_summary: PolicyLevel,
    /// Whether one pull request names one task: more than one `Task:` line or
    /// task id, a line that differs from the task the branch carries, or
    /// another new task record than its own. Accepts `block` or `warn`;
    /// default `warn`. At `warn` the other checks judge the pull request by
    /// the branch's task, else by the first one named, so none is skipped.
    /// Read it through [`GitPolicy::pr_one_task_level`]. The shipped policy
    /// file does not list it, so an older binary never meets the key.
    pub pr_one_task: PolicyLevel,
    /// Minimum impact level for incompatibility (major by default).
    /// Pre-1.0 projects can explicitly choose minor.
    pub pr_breaking_level: String,
    /// Markdown headings every PR body must carry (matched case-insensitively
    /// at `##`/`###` depth). A present-but-empty section — nothing but HTML
    /// comments and bare `-` bullets before the next heading — counts as
    /// missing. The built-in default (no policy file, or a file without this
    /// key) stays `["Summary", "Changes"]` so a binary upgrade alone never
    /// starts blocking; the scaffolded `policy.json` adds Reviews and Release
    /// impact. Enforced under `pr_sections`; updates preserve existing lists.
    pub pr_required_sections: Vec<String>,
    /// Headings required ONLY when the commit range touches non-docs files
    /// (docs-only = every changed path is `*.md`, `*.txt`, `LICENSE*`,
    /// `docs/**`, or a `.github` template; anything else — or an unresolvable
    /// range — counts as code). Default `["Testing"]`. Enforced under
    /// `pr_sections`.
    pub pr_code_sections: Vec<String>,
    /// The words a PR body may hold before `codeflow ci` warns (TSK-228,
    /// TSK-267): counted as a reader sees them, HTML comments left out.
    /// Default 1000; `0` turns the warning off. Advisory at every level,
    /// under `pr_sections` being active; never a blocking finding. The
    /// shipped policy file does not list it, so an older binary never meets
    /// the key.
    pub pr_body_max_words: u32,
    /// The level of CI's evidence check for tasks serving an epic journey.
    /// Read it through [`GitPolicy::work_records_level`].
    pub work_records: PolicyLevel,
    /// The level of the planning checks `work start` and `codeflow ci` run
    /// once per task, on any work prefix (TSK-133): the visible workgraph is
    /// valid, the branch's task has a record, and that record is anchored on
    /// its target. Accepts `block` or `warn`; default `warn`. Read it
    /// through [`GitPolicy::work_planning_level`].
    pub work_planning: PolicyLevel,
    /// Globs naming the project's product code (SPC-013 R-70, R-114). A
    /// range touching one needs a journey criterion. Every PR names its
    /// task or epic. `codeflow init` writes the default for the detected
    /// stack and `codeflow update` adds it once, keeping any value the
    /// project set. Absent (`null`), the binary assumes the stack default
    /// recorded in `.codeflow/project.toml`.
    pub product_paths: Option<Vec<String>>,
    /// Exact repository-relative document index files a planning amendment
    /// may carry, as declared on its target. Product and watched paths win.
    pub document_indexes: Vec<String>,
    /// Retired compatibility key, accepted and ignored (R-70).
    pub direct_changes: String,
    /// Trusted automation profiles (SPC-013 R-82). A profile applies in
    /// `codeflow ci` only when the actor the workflow passes and the head
    /// branch both match, and only as read from the target side of the
    /// range. It skips branch naming, the commit message shape rules and the
    /// PR Summary shape, and supplies content for the PR sections its bot
    /// omits; it never changes another level. Default empty.
    pub automation_profiles: Vec<AutomationProfile>,
    /// The decision about a kept brownfield PR template (SPC-013 R-84,
    /// R-115). Absent by default; `init` and `update` write `diagnosed`
    /// when a kept template's headings do not match the required sections.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pr_section_mapping: Option<PrSectionMapping>,
    /// The glob naming release branches (SPC-013 R-120). Read only from the
    /// policy at the default target's tip at the destination, never from a
    /// local ref or the range being judged; absent there, the built-in
    /// `integration/release-*` applies. A pattern that could match the
    /// default target or an epic line (`integration/EPC-*`) is refused.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_branch_pattern: Option<String>,
    /// Optional 40-hex commit SHA on the default target's first-parent history
    /// at or before which historical completions are treated as settled when
    /// synced into a line (TSK-1605). Read only from the policy at the trusted
    /// default tip, never from the receiving branch or head. Absent by default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub import_authority_settled_before: Option<String>,
    pub branch_naming: PolicyLevel,
    pub branch_prefixes: Vec<String>,
    pub secret_scan: PolicyLevel,
    /// The commit-time secret scan's engine (TSK-412): `builtin` (default)
    /// runs the built-in patterns; `gitleaks` also runs the pinned gitleaks
    /// binary, at the `secret_scan` level.
    pub secret_scan_engine: SecretScanEngine,
    pub path_policy: PolicyLevel,
    pub blocked_names: Vec<super::path_policy::BlockedName>,
    pub protected_paths: Vec<super::path_policy::ProtectedPath>,
    /// New or changed files the authority's `.gitignore` files exclude
    /// (TSK-323): `{level, allow: [{path, reason}]}`. Absent means level
    /// `warn` and no allowance. The shipped policy file does not list it,
    /// so an older binary never meets the key.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ignored_files: Option<super::path_policy::IgnoredFiles>,
    /// An explicit file size limit (TSK-323): `{limit, except_under}`.
    /// Absent, files over 1 MiB warn and over 10 MiB are refused in a new
    /// scaffold and reported elsewhere; set, it opts in and replaces the
    /// default. The shipped policy file does not list it, so an older
    /// binary never meets the key.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_file_bytes: Option<super::path_policy::MaxFileBytes>,
    /// Managed CI only: read from the trusted commit, default `trusted`.
    pub secret_scan_inline_allow: SecretScanInlineAllow,
    /// Unresolved conflict markers on the lines a change adds to a text
    /// file (TSK-170): the pre-commit hook judges the staged diff and
    /// `codeflow ci` the range. Level (off/warn/allow/block); default
    /// `block`. A file that must hold markers sets `conflict-marker-size`
    /// for its path in `.gitattributes`. Suspended by bootstrap grace.
    pub conflict_markers: PolicyLevel,
    /// What a change adds to `CHANGELOG.md`, judged by the changelog
    /// standard in `codeflow ci` (TSK-1773): `off` (the default), `warn` or
    /// `block`. The shipped policy file does not list it, so an older
    /// binary never meets the key. Suspended by bootstrap grace.
    pub changelog_standard: PolicyLevel,
    pub test_gate_on_push: PolicyLevel,
    pub security_review: PolicyLevel,
    pub dep_audit: PolicyLevel,
    /// Discarding locally unique uncommitted work (`checkout -- .`, `reset
    /// --hard`, `clean`, `stash drop`), judged by git-guard (TSK-172).
    /// Default `block`.
    pub discard_uncommitted: PolicyLevel,
    /// A native file edit in another checkout of the same repository, judged
    /// by edit-guard. Default `warn`: 4.3.1 had no such rule, so an update
    /// refuses nothing new.
    pub other_checkout_writes: PolicyLevel,
    /// Unsupported legacy key; discard checks do not read this list.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clean_regenerable: Option<Vec<String>>,
}

thread_local! {
    static NON_ASCII_ALIASING: std::cell::Cell<Option<bool>> =
        const { std::cell::Cell::new(None) };
}

/// Whether a ref name with a non-ASCII byte may name another ref, decided
/// for the scope of one invocation: whether the git directory is on a
/// case-insensitive filesystem ([`crate::hooks::repo::case_insensitive_git_dir`]).
/// A hook entry probes once; a test injects the result. Dropping the scope
/// restores the previous decision.
pub struct NonAsciiAliasingScope {
    previous: Option<bool>,
}

impl NonAsciiAliasingScope {
    /// Decide it as `value` until the scope ends.
    #[must_use]
    pub fn set(value: bool) -> Self {
        let previous = NON_ASCII_ALIASING.with(|cell| cell.replace(Some(value)));
        Self { previous }
    }

    /// Keep a decision already made; otherwise decide it with `probe`.
    #[must_use]
    pub fn decide(probe: impl FnOnce() -> bool) -> Self {
        match NON_ASCII_ALIASING.with(std::cell::Cell::get) {
            Some(value) => Self::set(value),
            None => Self::set(probe()),
        }
    }
}

impl Drop for NonAsciiAliasingScope {
    fn drop(&mut self) {
        NON_ASCII_ALIASING.with(|cell| cell.set(self.previous));
    }
}

/// Whether a ref name with a non-ASCII byte may name another ref here. An
/// undecided invocation counts as yes, failing closed.
#[must_use]
pub fn non_ascii_aliasing() -> bool {
    NON_ASCII_ALIASING
        .with(std::cell::Cell::get)
        .unwrap_or(true)
}

const DEFAULT_BRANCH_PREFIXES: &[&str] = &[
    "feat/",
    "fix/",
    "docs/",
    "refactor/",
    "test/",
    "chore/",
    "ci/",
    "hotfix/",
    "plan/",
    "task/",
    "spike/",
    "experiment/",
    INTEGRATION_BRANCH_PREFIX,
];

/// The PR sections every pull request needs by default.
pub const DEFAULT_PR_REQUIRED_SECTIONS: [&str; 2] = ["Summary", "Changes"];
/// The PR sections a pull request that changes code needs by default.
pub const DEFAULT_PR_CODE_SECTIONS: [&str; 1] = ["Testing"];

impl Default for GitPolicy {
    fn default() -> Self {
        Self {
            protected_branches: vec!["main".into(), "master".into()],
            commit_to_protected: PolicyLevel::Block,
            push_to_protected: PolicyLevel::Block,
            force_push_protected: PolicyLevel::Block,
            force_push_unprotected: PolicyLevel::Allow,
            delete_protected: PolicyLevel::Block,
            hard_reset_protected: PolicyLevel::Block,
            merge_to_protected: PolicyLevel::Block,
            pr_merge_to_protected: PolicyLevel::Block,
            agent_push_refused_branches: default_agent_push_refused_branches(),
            agent_remote_urls: Vec::new(),
            landed_default_branch: None,
            commit_body_set: false,
            commit_format_set: false,
            commit_length_set: false,
            local_ref_protection: PolicyLevel::Block,
            hook_integrity: PolicyLevel::Block,
            root_branch: String::new(),
            root_checkout_commits: PolicyLevel::Warn,
            worktree_locations: crate::root_checkout::DEFAULT_WORKTREE_LOCATIONS
                .iter()
                .map(ToString::to_string)
                .collect(),
            claim_remotes: Vec::new(),
            branch_name_omit_words: DEFAULT_BRANCH_NAME_OMIT_WORDS
                .iter()
                .map(ToString::to_string)
                .collect(),
            line_sync_interval: 0,
            remote_query_timeout_seconds: crate::git::remote_query::DEFAULT_TIMEOUT_SECONDS,
            remote_query_attempts: crate::git::remote_query::DEFAULT_ATTEMPTS,
            remote_fetch_timeout_seconds: crate::git::remote_query::DEFAULT_FETCH_TIMEOUT_SECONDS,
            required_checks: DEFAULT_REQUIRED_CHECKS
                .iter()
                .map(ToString::to_string)
                .collect(),
            commit_format: PolicyLevel::Warn,
            commit_length: PolicyLevel::Warn,
            commit_types: [
                "feat", "fix", "docs", "refactor", "test", "chore", "ci", "perf", "build", "revert",
            ]
            .iter()
            .map(ToString::to_string)
            .collect(),
            commit_desc_max_len: 50,
            commit_subject_max_len: 72,
            commit_body: PolicyLevel::Warn,
            commit_body_max_bullets: 3,
            commit_body_bullet_max_len: 72,
            commit_body_exempt_commits: Vec::new(),
            // Strict baseline: no extra footer tokens are allowed by default —
            // only `- ` bullets and the `BREAKING CHANGE:` footer. Every opt-in
            // list is empty and ticket enforcement is off; a project turns on
            // exactly what it needs (an agent fills every default-allowed slot).
            commit_footer_tokens: Vec::new(),
            commit_required_footers: Vec::new(),
            commit_ticket_keys: Vec::new(),
            commit_ticket_required: PolicyLevel::Off,
            commit_ticket_pattern: String::new(),
            // Empty by default: consumers declare their own contract surfaces.
            breaking_watch_paths: Vec::new(),
            ai_attribution: PolicyLevel::Warn,
            commit_emoji: PolicyLevel::Warn,
            policy_characters: PolicyLevel::Warn,
            pr_sections: PolicyLevel::Warn,
            pr_release_impact: PolicyLevel::Warn,
            pr_summary: PolicyLevel::Warn,
            pr_one_task: PolicyLevel::Warn,
            pr_breaking_level: "major".into(),
            pr_required_sections: DEFAULT_PR_REQUIRED_SECTIONS.map(String::from).to_vec(),
            pr_code_sections: DEFAULT_PR_CODE_SECTIONS.map(String::from).to_vec(),
            pr_body_max_words: 1000,
            work_records: PolicyLevel::Block,
            work_planning: PolicyLevel::Warn,
            product_paths: None,
            document_indexes: Vec::new(),
            direct_changes: "allow".to_string(),
            automation_profiles: Vec::new(),
            pr_section_mapping: None,
            release_branch_pattern: None,
            import_authority_settled_before: None,
            branch_naming: PolicyLevel::Warn,
            branch_prefixes: DEFAULT_BRANCH_PREFIXES
                .iter()
                .map(ToString::to_string)
                .collect(),
            secret_scan: PolicyLevel::Block,
            secret_scan_engine: SecretScanEngine::Builtin,
            path_policy: PolicyLevel::Block,
            blocked_names: super::path_policy::default_names(),
            protected_paths: Vec::new(),
            ignored_files: None,
            max_file_bytes: None,
            secret_scan_inline_allow: SecretScanInlineAllow::Trusted,
            conflict_markers: PolicyLevel::Block,
            changelog_standard: PolicyLevel::Off,
            test_gate_on_push: PolicyLevel::Block,
            security_review: PolicyLevel::Warn,
            dep_audit: PolicyLevel::Warn,
            discard_uncommitted: PolicyLevel::Block,
            other_checkout_writes: PolicyLevel::Warn,
            clean_regenerable: None,
        }
    }
}

impl GitPolicy {
    /// The effective `work_records` level: `warn` when the policy says so,
    /// `block` otherwise. A value outside `block | warn` (the strict
    /// validator rejects it) never switches the rules off.
    #[must_use]
    pub fn work_records_level(&self) -> PolicyLevel {
        if self.work_records == PolicyLevel::Warn {
            PolicyLevel::Warn
        } else {
            PolicyLevel::Block
        }
    }

    /// The level of the title lengths: `commit_length`, never stricter than
    /// a `commit_format` the file sets, as in 4.3.1. Without that key the
    /// default is `warn` where 4.3.1 had `block`, so there an explicit
    /// `commit_length` keeps its own level and an update takes no refusal
    /// away.
    #[must_use]
    pub fn commit_length_level(&self) -> PolicyLevel {
        if self.commit_length_set && !self.commit_format_set && self.commit_format.is_active() {
            self.commit_length
        } else {
            self.commit_length.lower(self.commit_format)
        }
    }

    /// Task line form warns. Existing configurations may still spell `block`.
    #[must_use]
    pub fn pr_one_task_level(&self) -> PolicyLevel {
        PolicyLevel::Warn
    }

    /// The effective `work_planning` level: `warn` when the policy says so,
    /// `block` otherwise, so no value switches the planning checks off.
    #[must_use]
    pub fn work_planning_level(&self) -> PolicyLevel {
        if self.work_planning == PolicyLevel::Warn {
            PolicyLevel::Warn
        } else {
            PolicyLevel::Block
        }
    }

    /// `true` when `branch` matches the protected list (names and globs).
    /// Reuses the security plane's matcher so all planes agree (D7).
    #[must_use]
    pub fn branch_is_protected(&self, branch: &str) -> bool {
        // A branch whose name is not valid UTF-8 cannot be matched against a
        // glob, and a guard that cannot tell does not allow: it is protected.
        if branch == NON_UTF8_BRANCH {
            return true;
        }
        let sec = SecurityPolicy {
            protected_branches: self.protected_branches.clone(),
            ..SecurityPolicy::defaults()
        };
        is_on_protected_branch(branch, &sec)
    }

    /// [`GitPolicy::branch_is_protected`] with ASCII case folded on both the
    /// name and the protected list, for git-guard and the
    /// reference-transaction hook, which judge names that become local refs.
    /// On a case-insensitive filesystem `refs/heads/MAIN` is the same loose
    /// ref as `refs/heads/main`, so those guards fail closed: on a
    /// case-sensitive filesystem a distinct `Main` is refused too while
    /// `main` is protected. Where [`non_ascii_aliasing`] holds, a name with a
    /// non-ASCII byte is protected too, since such a filesystem may fold it to
    /// an ASCII letter (`ſ` names the same file as `s`).
    #[must_use]
    pub fn branch_is_protected_any_case(&self, branch: &str) -> bool {
        if self.branch_is_protected(branch) || (!branch.is_ascii() && non_ascii_aliasing()) {
            return true;
        }
        let sec = SecurityPolicy {
            protected_branches: self
                .protected_branches
                .iter()
                .map(|name| name.to_ascii_lowercase())
                .collect(),
            ..SecurityPolicy::defaults()
        };
        is_on_protected_branch(&branch.to_ascii_lowercase(), &sec)
    }

    /// Whether `branch`, written under another spelling, folds onto a
    /// protected branch it does not name exactly (`MAIN` or `maſter` beside a
    /// protected `main` or `master`): the name and the protected list are
    /// compared after Unicode case folding (upper case, then lower case).
    #[must_use]
    pub fn branch_folds_onto_protected(&self, branch: &str) -> bool {
        let fold = |name: &str| name.to_uppercase().to_lowercase();
        let sec = SecurityPolicy {
            protected_branches: self
                .protected_branches
                .iter()
                .map(|name| fold(name))
                .collect(),
            ..SecurityPolicy::defaults()
        };
        !self.branch_is_protected(branch) && is_on_protected_branch(&fold(branch), &sec)
    }

    /// The entry that makes `branch` a branch an agent never pushes
    /// (TSK-1479 AC-15): a name in [`AGENT_PUSH_FLOOR`], the default branch
    /// this policy was read at, or an entry of
    /// [`agent_push_refused_branches`](GitPolicy::agent_push_refused_branches),
    /// each matched as git-guard matches a protected branch. `None` when
    /// none matches; an empty name matches nothing.
    #[must_use]
    pub fn agent_push_refusal(&self, branch: &str) -> Option<&str> {
        if branch.is_empty() {
            return None;
        }
        let mut entries: Vec<&str> = AGENT_PUSH_FLOOR.to_vec();
        entries.extend(self.landed_default_branch.as_deref());
        entries.extend(self.agent_push_refused_branches.iter().map(String::as_str));
        entries.into_iter().find(|entry| {
            let one = Self {
                protected_branches: vec![(*entry).to_string()],
                ..Self::default()
            };
            one.branch_is_protected_any_case(branch) || one.branch_folds_onto_protected(branch)
        })
    }

    /// [`GitPolicy::branch_is_protected`] for an exact name. A name that is
    /// not valid UTF-8 cannot be matched against a glob, so it is protected.
    #[must_use]
    pub fn branch_is_protected_name(&self, branch: &crate::git::GitName) -> bool {
        branch
            .rule_text()
            .map_or(true, |text| self.branch_is_protected(text))
    }

    /// `true` when `branch` starts with one of the sanctioned prefixes
    /// (charter §6.4). Protected branches are exempt — they are governed by
    /// the protection rules, not naming.
    #[must_use]
    pub fn branch_name_ok(&self, branch: &str) -> bool {
        if self.branch_is_protected(branch) {
            return true;
        }
        self.branch_prefixes.iter().any(|p| branch.starts_with(p))
    }

    /// The configured protected branch entries (names and glob patterns), for
    /// display when a bulk operation is judged to reach all of them.
    #[must_use]
    pub fn protected_branch_names(&self) -> Vec<String> {
        self.protected_branches.clone()
    }

    /// The footer-trailer tokens the body-shape check recognizes as sanctioned
    /// (ADR-0020): the opt-in `commit_footer_tokens`, every `commit_required_footers`
    /// entry (a required token is implicitly allowed), and every `commit_ticket_keys`
    /// entry (a ticket trailer is allowed when the ticket feature is on).
    /// `BREAKING CHANGE:` is always allowed and handled separately. Empty by
    /// default → the strict baseline (bullets plus `BREAKING CHANGE:` only).
    #[must_use]
    pub fn allowed_footer_tokens(&self) -> Vec<String> {
        let mut tokens = self.commit_footer_tokens.clone();
        for extra in self
            .commit_required_footers
            .iter()
            .chain(&self.commit_ticket_keys)
        {
            if !tokens.contains(extra) {
                tokens.push(extra.clone());
            }
        }
        tokens
    }

    /// The level of a missing required footer: the stricter of the level it
    /// had before 4.3.0 and `commit_format`. The level before was
    /// `commit_body`, and `block` in a file without that key. So no project
    /// loses the refusal through an update. Where `commit_body` is `off` or
    /// `allow` the footers are not checked, as before.
    #[must_use]
    pub fn commit_footer_level(&self) -> PolicyLevel {
        if !self.commit_body.is_active() {
            return self.commit_body;
        }
        if !self.commit_body_set
            || (!self.commit_format_set && self.commit_format.is_active())
            || self.commit_body == PolicyLevel::Block
            || self.commit_format == PolicyLevel::Block
        {
            PolicyLevel::Block
        } else {
            PolicyLevel::Warn
        }
    }

    /// `true` when `sha` is an exact 40-lowercase-hex commit SHA listed in
    /// `git.commit_body_exempt_commits`.
    #[must_use]
    pub fn commit_body_is_exempt(&self, sha: &str) -> bool {
        sha.len() == 40
            && sha.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            && self
                .commit_body_exempt_commits
                .iter()
                .any(|exempt| exempt == sha)
    }

    /// The first non-glob protected branch — used as the default integration
    /// base (e.g. for session-summary diff stats).
    #[must_use]
    pub fn default_base_branch(&self) -> Option<&str> {
        self.protected_branches
            .iter()
            .find(|b| !b.contains('*') && !b.contains('?'))
            .map(String::as_str)
    }
}

/// The `security` section of `.codeflow/policy.json` — the exec-guard posture
/// (ADR-0008, amended by ADR-0075). Separate from the `git` section:
/// `dangerous_commands` is accepted only as the explicit `block` marker and
/// remains enforced as a block despite a stale or hand-edited weaker value.
/// Unsupported legacy keys remain optional for policy-file compatibility.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SecuritySection {
    /// Destructive commands the `dangerous` module catches (rm -rf on `/`, `~`,
    /// or system dirs; `dd` to a block device; `mkfs`; fork bombs; recursive
    /// chmod/chown on system paths). Pinned to `block`: never legitimate in a
    /// project, so no sanctioned path exists — the guard is the hard line.
    pub dangerous_commands: PolicyLevel,
    /// Privilege escalation the `privilege` module catches (Unix and Windows
    /// launchers, direct, chained or wrapped in a shell `-c` string or
    /// `eval`; `LD_PRELOAD` and a `PATH` through `/tmp`). Default
    /// `block` (operator decision D5 of 2026-09-28, ADR-0075): the presets
    /// deny the plain forms without a prompt and the guard refuses the
    /// wrapped ones; the operator runs privileged commands.
    pub privilege_escalation: PolicyLevel,
    /// A headless peer run (`claude -p`, `codex exec`, `grok -p`), TSK-136.
    /// Peer seats run interactively; a headless run has no verified native
    /// session or recheckable thread. Default `block` (D4, ADR-0075); a
    /// project can set `headless_peer_runs` to warn or off.
    pub headless_peer_runs: PolicyLevel,
    /// Unsupported legacy key; accepted values have no effect.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub script_bypass: Option<PolicyLevel>,
    /// Outward actions the text rules cannot spell: publishing, releases,
    /// tag pushes and account changes behind flags or wrappers (TSK-172).
    /// Default `block`.
    pub outward_actions: PolicyLevel,
    /// Unsupported legacy key; interpreter checks do not read this level.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interpreter_scan: Option<PolicyLevel>,
    /// Shell reads of the secret stores (TSK-172). Default `block`.
    pub secret_reads: PolicyLevel,
    /// Unsupported legacy key; landed-policy checks do not read this level.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enforcement_baseline: Option<PolicyLevel>,
    /// Unsupported legacy key; workflow push checks do not read this value.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workflow_pushes: Option<String>,
    /// Unsupported legacy key; accepted values have no effect.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandbox_retry: Option<String>,
    /// Unsupported legacy entries; accepted values have no effect.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandbox_retry_allow: Option<Vec<serde_json::Value>>,
    /// Which text rule the exec guard applies (TSK-397): `strict`, the
    /// default, adds the strict rule to every shell call; `relaxed`, the
    /// operator's choice, applies the line's rule and verifies nothing.
    #[serde(skip_serializing_if = "TextGuard::is_strict")]
    pub text_guard: TextGuard,
    /// Commands that end programs by name or pattern (`pkill`, `killall`,
    /// `kill` given numbers from `pgrep`, `pidof` or `xargs`), which can end
    /// the programs of every other session of the same account (TSK-1830).
    /// Default `warn`, also when the key is absent: 4.3.1 had no such rule, so
    /// an update refuses nothing new. The default policy does not write it,
    /// so an older binary never meets the key.
    #[serde(skip_serializing_if = "PolicyLevel::is_warn")]
    pub process_kill: PolicyLevel,
}

/// The `security.text_guard` values.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TextGuard {
    /// The strict rule applies to every shell call.
    #[default]
    Strict,
    /// The line's rule, by the operator's choice; honoured only from the
    /// remote-tracking refs as last fetched.
    Relaxed,
}

impl TextGuard {
    /// Whether this is the default, `strict`.
    #[must_use]
    pub fn is_strict(&self) -> bool {
        *self == Self::Strict
    }
}

impl Default for SecuritySection {
    fn default() -> Self {
        Self {
            dangerous_commands: PolicyLevel::Block,
            privilege_escalation: PolicyLevel::Block,
            headless_peer_runs: PolicyLevel::Block,
            script_bypass: None,
            outward_actions: PolicyLevel::Block,
            interpreter_scan: None,
            secret_reads: PolicyLevel::Block,
            enforcement_baseline: None,
            workflow_pushes: None,
            sandbox_retry: None,
            sandbox_retry_allow: None,
            text_guard: TextGuard::Strict,
            process_kill: PolicyLevel::Warn,
        }
    }
}

/// The `guidance` section of `.codeflow/policy.json`: advisory rule
/// reminders the session hooks add to the agent's context (TSK-128). They
/// never block: an active level adds text, an inactive one adds nothing.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(default)]
pub struct GuidanceSection {
    /// The one-line rule reminder the prompt-submit hook adds when a prompt
    /// asks for a duration, a status or a complex explanation. Default
    /// `warn`; `off` or `allow` turns it off. `block` is refused by
    /// validation and acts as `warn`: a reminder never stops a prompt.
    pub prompt_reminders: PolicyLevel,
}

impl Default for GuidanceSection {
    fn default() -> Self {
        Self {
            prompt_reminders: PolicyLevel::Warn,
        }
    }
}

/// Full `.codeflow/policy.json` shape (only the parts the hook plane reads).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Policy {
    pub schema_version: u32,
    pub git: GitPolicy,
    pub security: SecuritySection,
    pub guidance: GuidanceSection,
}

/// Where [`Policy::load`] sources the effective policy from — for callers that
/// report which ruleset is enforced (e.g. `codeflow ci`) or why loading refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicySource {
    /// `.codeflow/policy.json` exists and parses — the project's own rules.
    ProjectFile,
    /// The file exists but does not parse; loading refuses.
    MalformedFile,
    /// No policy file — built-in charter defaults apply.
    Absent,
    /// Existing policy could not be read; enforcement must refuse.
    UnreadableFile(String),
}

impl Policy {
    /// Decode the text of a policy file, and note whether it holds
    /// `git.commit_body`, which
    /// [`GitPolicy::commit_footer_level`] depends on.
    /// # Errors
    /// The text is not a policy.
    pub fn parse(text: &str) -> Result<Self, serde_json::Error> {
        let mut policy: Self = serde_json::from_str(text)?;
        let raw: serde_json::Value = serde_json::from_str(text)?;
        policy.git.commit_body_set = super::adoption::git_key_present(&raw, "commit_body");
        policy.git.commit_format_set = super::adoption::git_key_present(&raw, "commit_format");
        policy.git.commit_length_set = super::adoption::git_key_present(&raw, "commit_length");
        Ok(policy)
    }

    /// Read optional project policy, refusing unreadable or malformed input.
    /// # Errors
    /// An existing policy cannot be read or decoded.
    pub fn load(root: &Path) -> Result<Self, String> {
        Self::load_file(&root.join(".codeflow").join("policy.json"))
    }

    /// [`Policy::load`] for a caller inside the display boundary of
    /// `codeflow update` (TSK-1029): a failure names the file and the I/O
    /// category or the parse place, built as `Shown` text.
    /// # Errors
    /// An existing policy cannot be read or decoded.
    pub fn load_shown(root: &Path) -> Result<Self, crate::scaffold::Shown> {
        use crate::scaffold::{ParsePlace, Shown};
        let path = root.join(".codeflow").join("policy.json");
        let unreadable = |error: std::io::Error| {
            crate::shown!("cannot read {}: {}", Shown::path(&path), Shown::io(&error))
        };
        if crate::absence::proven_absent(&path).map_err(unreadable)? {
            return Ok(Self::default());
        }
        let text = std::fs::read_to_string(&path).map_err(unreadable)?;
        Self::parse(&text).map_err(|error| {
            crate::shown!(
                "cannot parse policy {}: {}",
                Shown::path(&path),
                Shown::place(&ParsePlace::json(&error))
            )
        })
    }

    /// Describe the source without converting unreadable input into absence.
    #[must_use]
    pub fn source(root: &Path) -> PolicySource {
        match optional_text(&root.join(".codeflow/policy.json")) {
            Ok(None) => PolicySource::Absent,
            Ok(Some(data)) => match serde_json::from_str::<Self>(&data) {
                Ok(_) => PolicySource::ProjectFile,
                Err(_) => PolicySource::MalformedFile,
            },
            Err(error) => PolicySource::UnreadableFile(error),
        }
    }

    /// Read a policy file; only genuine absence selects built-in policy.
    /// # Errors
    /// An existing policy cannot be read or decoded.
    pub fn load_file(path: &Path) -> Result<Self, String> {
        match optional_text(path)? {
            // The parser quotes the offending value, which the project wrote
            // and which can be a secret, so only its place is shown
            // (TSK-1029).
            Some(data) => Self::parse(&data).map_err(|error| {
                format!(
                    "cannot parse policy {}: {}",
                    path.display(),
                    crate::scaffold::json_error(&error)
                )
            }),
            None => Ok(Self::default()),
        }
    }

    /// Load the policy as the enforcement planes should apply it.
    ///
    /// Bootstrap grace (`policy_armed = false` in `.codeflow/project.toml`,
    /// charter AC #1) suspends every rule except `secret_scan` — but ONLY for
    /// its real purpose, the very first scaffold commit. Grace is honored only
    /// while the repo has no commit yet (the pre-scaffold-commit window); once
    /// any commit exists the flag is treated as armed regardless of its value,
    /// so `policy_armed = false` is not a persistent, agent-flippable
    /// off-switch (ADR-0009). Secrets are never graced (charter §6.3). Returns
    /// the effective policy and whether the policy is armed.
    /// # Errors
    /// Policy or project configuration cannot be read.
    pub fn load_effective(root: &Path) -> Result<(Self, bool), String> {
        let mut policy = Self::load(root)?;
        for warning in super::policy_schema::deprecation_warnings(root)
            .into_iter()
            .filter(|warning| super::policy_schema::first_unsupported_warning(&warning.text))
        {
            eprintln!("{}", warning.line("codeflow policy", "warning"));
        }
        let armed = effective_armed(root)?;
        if !armed {
            policy.git.suspend_for_bootstrap();
        }
        Ok((policy, armed))
    }
}

/// Whether the enforcement planes should treat the policy as armed.
///
/// `policy_armed = true` (the fail-safe default) is always armed. A disarmed
/// flag is honored only in the pre-first-commit bootstrap window: the moment a
/// scaffold (or any) commit exists, a disarmed flag is ignored and the policy
/// is armed. This confines the grace to its intended purpose — letting the
/// first scaffold commit through — and neutralizes a mid-session re-disarm
/// (ADR-0009). The complementary `git.hook_integrity` write-block stops an
/// agent flipping the flag via Bash; this makes the flip inert however it is
/// written (e.g. via a non-Bash editor the git-guard never sees).
fn effective_armed(root: &Path) -> Result<bool, String> {
    Ok(policy_armed(root)? || repo_has_commit(root)?)
}

/// `true` when the repository containing `root` has at least one commit.
/// A fresh repo with an unborn HEAD (the scaffold-commit window) has none;
/// a proven non-repository has none. Unreadable existing repository metadata
/// refuses instead of enabling bootstrap grace.
fn repo_has_commit(root: &Path) -> Result<bool, String> {
    let Some(repo) = super::repo::open(root)? else {
        return Ok(false);
    };
    let result = match repo.head() {
        Ok(head) => Ok(head.target().is_some()),
        Err(error) if error.code() == git2::ErrorCode::UnbornBranch => Ok(false),
        Err(error) => Err(format!("cannot read repository HEAD: {error}")),
    };
    result
}

impl GitPolicy {
    /// Turn off every rule except the secret scan (bootstrap grace).
    pub fn suspend_for_bootstrap(&mut self) {
        self.commit_to_protected = PolicyLevel::Off;
        self.push_to_protected = PolicyLevel::Off;
        self.force_push_protected = PolicyLevel::Off;
        self.force_push_unprotected = PolicyLevel::Off;
        self.delete_protected = PolicyLevel::Off;
        self.hard_reset_protected = PolicyLevel::Off;
        self.merge_to_protected = PolicyLevel::Off;
        self.pr_merge_to_protected = PolicyLevel::Off;
        self.local_ref_protection = PolicyLevel::Off;
        self.hook_integrity = PolicyLevel::Off;
        self.root_checkout_commits = PolicyLevel::Off;
        self.commit_format = PolicyLevel::Off;
        self.commit_length = PolicyLevel::Off;
        self.commit_body = PolicyLevel::Off;
        // Neutralize the footer/ticket opt-ins so the scaffold commit is never
        // walled by a required trailer during the pre-first-commit grace window.
        self.commit_ticket_required = PolicyLevel::Off;
        self.commit_ticket_keys = Vec::new();
        self.commit_required_footers = Vec::new();
        self.ai_attribution = PolicyLevel::Off;
        self.commit_emoji = PolicyLevel::Off;
        self.policy_characters = PolicyLevel::Off;
        self.pr_sections = PolicyLevel::Off;
        self.pr_release_impact = PolicyLevel::Off;
        self.pr_summary = PolicyLevel::Off;
        self.branch_naming = PolicyLevel::Off;
        self.conflict_markers = PolicyLevel::Off;
        self.changelog_standard = PolicyLevel::Off;
        self.test_gate_on_push = PolicyLevel::Off;
        self.security_review = PolicyLevel::Off;
        self.dep_audit = PolicyLevel::Off;
    }
}

/// Read the raw `policy_armed` flag from `.codeflow/project.toml`.
///
/// Absent file, absent key, or parse failure all mean **armed** — the
/// fail-safe direction. Init writes `policy_armed = false`, makes the
/// scaffold commit, then flips it to `true`. Callers enforcing policy should
/// use `effective_armed` (via [`Policy::load_effective`]), which additionally
/// ignores a disarmed flag once the repo has a commit (ADR-0009); this raw
/// reader is the on-disk value only.
/// # Errors
/// Existing project settings or an explicitly supplied flag are invalid.
pub fn policy_armed(root: &Path) -> Result<bool, String> {
    let project = read_project_toml(root)?;
    match project.as_ref().and_then(|value| value.get("policy_armed")) {
        None => Ok(true),
        Some(value) => value
            .as_bool()
            .ok_or_else(|| "policy_armed must be a boolean".into()),
    }
}

/// The largest policy or project settings file read, in the working copy or
/// as a committed blob (TSK-397 security review SEC01-3).
pub(crate) const SETTINGS_READ_LIMIT: u64 = 4 * 1024 * 1024;

/// Read an optional configuration file. Only proven absence selects a default;
/// existing entries and unresolved ancestors remain unreadable inputs. The
/// read is bounded and never waits: a fifo, directory, device or file over
/// [`SETTINGS_READ_LIMIT`] is unreadable, which the guards refuse.
/// # Errors
/// The file cannot be read as text.
pub(crate) fn optional_text(path: &Path) -> Result<Option<String>, String> {
    let unreadable = |error: std::io::Error| format!("cannot read {}: {error}", path.display());
    if crate::absence::proven_absent(path).map_err(unreadable)? {
        return Ok(None);
    }
    let bytes = crate::bounded_file::read_bounded_following(path, SETTINGS_READ_LIMIT)
        .map_err(unreadable)?;
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| format!("cannot read {}: not UTF-8", path.display()))
}

/// Parse optional project settings without hiding obtaining errors.
/// # Errors
/// Existing settings cannot be read or parsed.
pub fn read_project_toml(root: &Path) -> Result<Option<toml::Value>, String> {
    optional_text(&root.join(".codeflow/project.toml"))?
        .map(|text| {
            toml::from_str(&text).map_err(|error: toml::de::Error| {
                format!("cannot parse project settings: {}", error.message())
            })
        })
        .transpose()
}

#[cfg(test)]
mod tests {

    #[cfg(unix)]
    #[test]
    fn r18_dangling_policy_and_ancestor_refuse_defaults() {
        for leaf in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let config = dir.path().join(".codeflow");
            let path = config.join("policy.json");
            if leaf {
                std::fs::create_dir(&config).unwrap();
            }
            std::os::unix::fs::symlink(
                dir.path().join("missing"),
                if leaf { &path } else { &config },
            )
            .unwrap();
            assert!(Policy::load_file(&path).is_err(), "leaf={leaf}");
            assert!(super::super::policy_schema::validate_policy_file(&path).is_err());
            assert!(super::super::adoption::raw_policy(dir.path()).is_err());
            assert!(matches!(
                Policy::source(dir.path()),
                PolicySource::UnreadableFile(_)
            ));
        }
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".codeflow")).unwrap();
        assert!(Policy::load_file(&dir.path().join(".codeflow/policy.json")).is_ok());
        assert_eq!(Policy::source(dir.path()), PolicySource::Absent);
    }

    use super::*;

    #[test]
    fn test_defaults_match_charter_6_1() {
        let g = GitPolicy::default();
        assert_eq!(g.protected_branches, vec!["main", "master"]);
        assert_eq!(g.commit_to_protected, PolicyLevel::Block);
        assert_eq!(g.push_to_protected, PolicyLevel::Block);
        assert_eq!(g.force_push_protected, PolicyLevel::Block);
        assert_eq!(g.force_push_unprotected, PolicyLevel::Allow);
        assert_eq!(g.delete_protected, PolicyLevel::Block);
        assert_eq!(g.hard_reset_protected, PolicyLevel::Block);
        assert_eq!(g.merge_to_protected, PolicyLevel::Block);
        assert_eq!(g.pr_merge_to_protected, PolicyLevel::Block);
        assert_eq!(g.local_ref_protection, PolicyLevel::Block);
        assert_eq!(g.commit_format, PolicyLevel::Warn);
        assert_eq!(g.commit_types.len(), 10);
        // The rules of form warn (operator decision of 2026-12-23): title
        // lengths, body, branch name, PR sections and Summary, planning order
        // and one task for each pull request. The commit type is a refusal.
        assert_eq!(g.commit_length, PolicyLevel::Warn);
        assert_eq!(g.pr_one_task, PolicyLevel::Warn);
        assert_eq!(g.work_planning, PolicyLevel::Warn);
        // Restored v1 commit standard (ADR-0020): 50-char description, 72-char
        // subject line, and a body-shape rule (≤3 bullets, ≤72 each).
        assert_eq!(g.commit_desc_max_len, 50);
        assert_eq!(g.commit_subject_max_len, 72);
        assert_eq!(g.commit_body, PolicyLevel::Warn);
        assert_eq!(g.commit_body_max_bullets, 3);
        assert_eq!(g.commit_body_bullet_max_len, 72);
        // Footer/ticket amendment (ADR-0020): strict baseline — every footer
        // opt-in is empty and ticket enforcement is off. Only `- ` bullets and
        // the `BREAKING CHANGE:` footer are allowed until a project opts in.
        assert!(g.commit_footer_tokens.is_empty());
        assert!(g.commit_required_footers.is_empty());
        assert!(g.commit_ticket_keys.is_empty());
        assert_eq!(g.commit_ticket_required, PolicyLevel::Off);
        assert!(g.commit_ticket_pattern.is_empty());
        assert!(g.allowed_footer_tokens().is_empty());
        // The contract-surface tripwire ships empty — consumers declare their own.
        assert!(g.breaking_watch_paths.is_empty());
        assert_eq!(g.ai_attribution, PolicyLevel::Warn);
        assert_eq!(g.commit_emoji, PolicyLevel::Warn);
        // A writing guideline: it reports, and only a project that opts in
        // (CodeFlow itself) blocks on it.
        assert_eq!(g.policy_characters, PolicyLevel::Warn);
        // PR-body structure: the doctrine sections ship at warn.
        assert_eq!(g.pr_sections, PolicyLevel::Warn);
        // The built-in default must not grow: a repository without an explicit
        // list would start blocking on a binary upgrade alone.
        assert_eq!(g.pr_required_sections, vec!["Summary", "Changes"]);
        assert_eq!(g.pr_release_impact, PolicyLevel::Warn);
        // The Summary shape warns by default (ADR-0071 note of 2026-12-23,
        // which replaces the refusal of 2026-10-03); a project raises it here.
        assert_eq!(g.pr_summary, PolicyLevel::Warn);
        assert_eq!(g.work_records, PolicyLevel::Block);
        assert_eq!(g.pr_breaking_level, "major");
        assert_eq!(g.pr_code_sections, vec!["Testing"]);
        // The PR body length warning's default (TSK-228); a project tunes or
        // turns it off with this key (TSK-267).
        assert_eq!(g.pr_body_max_words, 1000);
        let older: Policy = serde_json::from_str(r#"{"git": {"pr_sections": "warn"}}"#).unwrap();
        assert_eq!(
            older.git.pr_body_max_words, 1000,
            "an older file keeps the default"
        );
        let off: Policy = serde_json::from_str(r#"{"git": {"pr_body_max_words": 0}}"#).unwrap();
        assert_eq!(off.git.pr_body_max_words, 0);
        assert_eq!(g.branch_naming, PolicyLevel::Warn);
        assert_eq!(g.branch_prefixes.len(), 13);
        assert_eq!(g.secret_scan, PolicyLevel::Block);
        assert_eq!(g.test_gate_on_push, PolicyLevel::Block);
        // Security / red-team gates bootstrap at `warn` (ADR-0016); they
        // harden to `block` in a later slice, as test_gate_on_push did once
        // its push set became fast (TSK-132).
        assert_eq!(g.security_review, PolicyLevel::Warn);
        assert_eq!(g.dep_audit, PolicyLevel::Warn);
    }

    #[test]
    fn test_defaults_match_shipped_scaffold_policy() {
        // The embedded scaffold asset and the in-code defaults must agree.
        let asset = include_str!("../../../../assets/base/policy.json");
        let from_asset: Policy = serde_json::from_str(asset).unwrap();
        let defaults = GitPolicy::default();
        assert_eq!(
            from_asset.git.protected_branches,
            defaults.protected_branches
        );
        assert_eq!(from_asset.git.commit_types, defaults.commit_types);
        assert_eq!(
            from_asset.git.commit_desc_max_len,
            defaults.commit_desc_max_len
        );
        assert_eq!(
            from_asset.git.commit_subject_max_len,
            defaults.commit_subject_max_len
        );
        assert_eq!(from_asset.git.commit_body, defaults.commit_body);
        assert_eq!(
            from_asset.git.commit_body_max_bullets,
            defaults.commit_body_max_bullets
        );
        assert_eq!(
            from_asset.git.commit_body_bullet_max_len,
            defaults.commit_body_bullet_max_len
        );
        assert_eq!(
            from_asset.git.commit_footer_tokens,
            defaults.commit_footer_tokens
        );
        assert_eq!(
            from_asset.git.commit_required_footers,
            defaults.commit_required_footers
        );
        assert_eq!(
            from_asset.git.commit_ticket_keys,
            defaults.commit_ticket_keys
        );
        assert_eq!(
            from_asset.git.commit_ticket_required,
            defaults.commit_ticket_required
        );
        assert_eq!(
            from_asset.git.commit_ticket_pattern,
            defaults.commit_ticket_pattern
        );
        assert_eq!(
            from_asset.git.breaking_watch_paths,
            defaults.breaking_watch_paths
        );
        assert_eq!(from_asset.git.pr_sections, defaults.pr_sections);
        assert_eq!(from_asset.git.pr_release_impact, defaults.pr_release_impact);
        assert_eq!(from_asset.git.pr_summary, defaults.pr_summary);
        assert_eq!(from_asset.git.pr_breaking_level, defaults.pr_breaking_level);
        // Release impact is conditional even in an older installed four-section
        // policy. WP2 removes it from the scaffold; the unconditional list is
        // the same with either scaffold version.
        assert_eq!(
            from_asset
                .git
                .pr_required_sections
                .iter()
                .filter(|section| section.as_str() != "Release impact")
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["Summary", "Changes", "Reviews"]
        );
        assert_eq!(defaults.pr_required_sections, ["Summary", "Changes"]);
        assert_eq!(from_asset.git.pr_code_sections, defaults.pr_code_sections);
        assert_eq!(from_asset.git.branch_prefixes, defaults.branch_prefixes);
        assert_eq!(from_asset.git.test_gate_on_push, defaults.test_gate_on_push);
        assert_eq!(from_asset.git.security_review, defaults.security_review);
        assert_eq!(from_asset.git.dep_audit, defaults.dep_audit);
        assert_eq!(
            from_asset.git.merge_to_protected,
            defaults.merge_to_protected
        );
        assert_eq!(
            from_asset.git.pr_merge_to_protected,
            defaults.pr_merge_to_protected
        );
        assert_eq!(
            from_asset.git.local_ref_protection,
            defaults.local_ref_protection
        );
        assert_eq!(
            from_asset.git.force_push_unprotected,
            defaults.force_push_unprotected
        );
    }

    #[test]
    fn test_security_section_defaults() {
        // ADR-0075: agent sessions refuse instead of prompting, so the
        // operator's action families default to block (D4, D5).
        let s = SecuritySection::default();
        assert_eq!(s.dangerous_commands, PolicyLevel::Block);
        assert_eq!(s.privilege_escalation, PolicyLevel::Block);
        assert_eq!(s.headless_peer_runs, PolicyLevel::Block);
        assert!(s.script_bypass.is_none());
        for level in [s.outward_actions, s.secret_reads] {
            assert_eq!(level, PolicyLevel::Block);
        }
        assert!(s.interpreter_scan.is_none());
        assert!(s.enforcement_baseline.is_none());
        assert!(s.workflow_pushes.is_none());
        assert!(s.sandbox_retry.is_none());
        assert!(s.sandbox_retry_allow.is_none());
    }

    #[test]
    fn test_policy_default_carries_security_section() {
        let p = Policy::default();
        assert_eq!(p.security.dangerous_commands, PolicyLevel::Block);
        assert_eq!(p.security.privilege_escalation, PolicyLevel::Block);
    }

    #[test]
    fn test_security_section_missing_falls_back_to_defaults() {
        // Consumer policy.json predating ADR-0008 has no `security` key; the
        // struct-level serde default must fill it with the strict baseline.
        let p: Policy = serde_json::from_str(r#"{"schema_version":1,"git":{}}"#).unwrap();
        assert_eq!(p.security.dangerous_commands, PolicyLevel::Block);
        assert_eq!(p.security.privilege_escalation, PolicyLevel::Block);
    }

    #[test]
    fn test_shipped_asset_security_matches_defaults() {
        let asset = include_str!("../../../../assets/base/policy.json");
        let from_asset: Policy = serde_json::from_str(asset).unwrap();
        // Every shipped security value is the built-in default, so a project
        // without the section is judged exactly as a fresh install.
        assert_eq!(
            serde_json::to_value(&from_asset.security).unwrap(),
            serde_json::to_value(SecuritySection::default()).unwrap()
        );
        assert_eq!(from_asset.git.discard_uncommitted, PolicyLevel::Block);
        assert_eq!(
            from_asset.git.clean_regenerable,
            GitPolicy::default().clean_regenerable
        );
        assert!(
            asset.contains("\"headless_peer_runs\": \"block\""),
            "the shipped policy states the headless peer level"
        );
    }

    #[test]
    fn test_policy_level_parse_all() {
        for (s, l) in [
            ("\"block\"", PolicyLevel::Block),
            ("\"warn\"", PolicyLevel::Warn),
            ("\"allow\"", PolicyLevel::Allow),
            ("\"off\"", PolicyLevel::Off),
        ] {
            let parsed: PolicyLevel = serde_json::from_str(s).unwrap();
            assert_eq!(parsed, l);
        }
    }

    #[test]
    fn test_policy_level_is_active() {
        assert!(PolicyLevel::Block.is_active());
        assert!(PolicyLevel::Warn.is_active());
        assert!(!PolicyLevel::Allow.is_active());
        assert!(!PolicyLevel::Off.is_active());
    }

    #[test]
    fn test_load_missing_returns_strict_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let p = Policy::load(dir.path()).unwrap();
        assert_eq!(p.git.commit_to_protected, PolicyLevel::Block);
    }

    #[test]
    fn test_load_malformed_refuses() {
        let dir = tempfile::tempdir().unwrap();
        let cf = dir.path().join(".codeflow");
        std::fs::create_dir_all(&cf).unwrap();
        std::fs::write(cf.join("policy.json"), "{ nope").unwrap();
        assert!(Policy::load(dir.path()).is_err());
    }

    #[test]
    fn r16_missing_existing_head_cannot_enable_bootstrap_grace() {
        let dir = tempfile::tempdir().unwrap();
        let repo = git2::Repository::init(dir.path()).unwrap();
        std::fs::remove_file(repo.path().join("HEAD")).unwrap();
        std::fs::create_dir_all(dir.path().join(".codeflow")).unwrap();
        std::fs::write(
            dir.path().join(".codeflow/project.toml"),
            "policy_armed = false\n",
        )
        .unwrap();
        assert!(Policy::load_effective(dir.path()).is_err());
    }

    #[test]
    fn test_source_reports_file_malformed_and_absent() {
        // Mirrors the load_file outcomes so callers can report honestly
        // which ruleset (project file vs charter defaults) is enforced.
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Policy::source(dir.path()), PolicySource::Absent);
        let cf = dir.path().join(".codeflow");
        std::fs::create_dir_all(&cf).unwrap();
        std::fs::write(cf.join("policy.json"), "{ nope").unwrap();
        assert_eq!(Policy::source(dir.path()), PolicySource::MalformedFile);
        std::fs::write(cf.join("policy.json"), r#"{"schema_version":1}"#).unwrap();
        assert_eq!(Policy::source(dir.path()), PolicySource::ProjectFile);
    }

    #[test]
    fn test_load_partial_keeps_defaults_for_missing_keys() {
        let dir = tempfile::tempdir().unwrap();
        let cf = dir.path().join(".codeflow");
        std::fs::create_dir_all(&cf).unwrap();
        std::fs::write(
            cf.join("policy.json"),
            r#"{"schema_version":1,"git":{"protected_branches":["main","release/*"],"commit_format":"warn"}}"#,
        )
        .unwrap();
        let p = Policy::load(dir.path()).unwrap();
        assert_eq!(p.git.protected_branches, vec!["main", "release/*"]);
        assert_eq!(p.git.commit_format, PolicyLevel::Warn);
        // Untouched keys keep charter defaults.
        assert_eq!(p.git.push_to_protected, PolicyLevel::Block);
        assert_eq!(p.git.commit_types.len(), 10);
    }

    #[test]
    fn test_glob_extension_release_star_is_protected() {
        // AC #3: adding release/* to protected_branches is honored with no
        // code change.
        let g = GitPolicy {
            protected_branches: vec!["main".into(), "release/*".into()],
            ..GitPolicy::default()
        };
        assert!(g.branch_is_protected("main"));
        assert!(g.branch_is_protected("release/v2.0"));
        assert!(!g.branch_is_protected("feat/release-notes"));
    }

    /// TSK-381 round 3: the guards fold ASCII case on both sides and fail
    /// closed; an unrelated branch stays free.
    #[test]
    fn test_branch_is_protected_any_case_folds_names_and_globs() {
        let g = GitPolicy {
            protected_branches: vec!["main".into(), "Release/*".into()],
            ..GitPolicy::default()
        };
        for name in ["main", "MAIN", "Main", "release/v2", "RELEASE/v2"] {
            assert!(g.branch_is_protected_any_case(name), "{name}");
        }
        assert!(
            !g.branch_is_protected("MAIN"),
            "the exact check is unchanged"
        );
        assert!(!g.branch_is_protected_any_case("feat/Main"));
        assert!(!g.branch_is_protected_any_case("mainline"));
        // SF-3: APFS folds `ſ` to `s`. Undecided or on a case-insensitive
        // git directory, any non-ASCII name fails closed; on a case-sensitive
        // one it is an ordinary name.
        assert!(g.branch_is_protected_any_case("ma\u{17f}ter"));
        assert!(g.branch_is_protected_any_case("feat/caf\u{e9}"));
        {
            let _insensitive = NonAsciiAliasingScope::set(true);
            assert!(g.branch_is_protected_any_case("ma\u{17f}ter"));
        }
        let _sensitive = NonAsciiAliasingScope::set(false);
        assert!(!g.branch_is_protected_any_case("ma\u{17f}ter"));
        assert!(!g.branch_is_protected_any_case("feat/caf\u{e9}"));
        assert!(
            g.branch_is_protected_any_case("MAIN"),
            "ASCII folding stays"
        );
    }

    #[test]
    fn test_branch_name_ok() {
        let g = GitPolicy::default();
        assert!(g.branch_name_ok("feat/v2-hooks"));
        assert!(g.branch_name_ok("spike/idea"));
        assert!(!g.branch_name_ok("my-cool-branch"));
        // Protected branches are exempt from naming.
        assert!(g.branch_name_ok("main"));
    }

    #[test]
    fn test_default_prefixes_include_integration() {
        // Body-of-work epics land their tasks on an `integration/<epic>` branch
        // (see cf-method, "Managing a body of work"), so the prefix must be a
        // sanctioned default in every plane.
        let g = GitPolicy::default();
        assert!(g.branch_prefixes.iter().any(|p| p == "integration/"));
        assert!(g.branch_name_ok("integration/ep-12-new-flow"));
    }

    #[test]
    fn test_default_prefixes_include_durable_tasks() {
        let g = GitPolicy::default();
        assert!(g.branch_prefixes.iter().any(|p| p == "task/"));
        assert!(g.branch_name_ok("task/TSK-014-account-recovery"));
    }

    #[test]
    fn test_policy_armed_defaults_true() {
        let dir = tempfile::tempdir().unwrap();
        assert!(policy_armed(dir.path()).unwrap());
    }

    #[test]
    fn test_policy_armed_false_during_bootstrap() {
        let dir = tempfile::tempdir().unwrap();
        let cf = dir.path().join(".codeflow");
        std::fs::create_dir_all(&cf).unwrap();
        std::fs::write(
            cf.join("project.toml"),
            "schema_version = 1\npolicy_armed = false\n",
        )
        .unwrap();
        assert!(!policy_armed(dir.path()).unwrap());
    }

    #[test]
    fn test_load_effective_grace_keeps_secret_scan() {
        let dir = tempfile::tempdir().unwrap();
        let cf = dir.path().join(".codeflow");
        std::fs::create_dir_all(&cf).unwrap();
        std::fs::write(cf.join("project.toml"), "policy_armed = false\n").unwrap();
        let (policy, armed) = Policy::load_effective(dir.path()).unwrap();
        assert!(!armed);
        assert_eq!(policy.git.commit_to_protected, PolicyLevel::Off);
        assert_eq!(policy.git.push_to_protected, PolicyLevel::Off);
        assert_eq!(policy.git.merge_to_protected, PolicyLevel::Off);
        assert_eq!(policy.git.pr_merge_to_protected, PolicyLevel::Off);
        assert_eq!(policy.git.local_ref_protection, PolicyLevel::Off);
        assert_eq!(policy.git.commit_format, PolicyLevel::Off);
        assert_eq!(policy.git.commit_body, PolicyLevel::Off);
        // The security / red-team gates are advisory (warn) defaults, so — like
        // test_gate_on_push — bootstrap grace suspends them (ADR-0016).
        assert_eq!(policy.git.security_review, PolicyLevel::Off);
        assert_eq!(policy.git.dep_audit, PolicyLevel::Off);
        // Secrets are never graced (charter §6.3).
        assert_eq!(policy.git.secret_scan, PolicyLevel::Block);
    }

    #[test]
    fn test_policy_with_the_removed_human_authorization_key_still_loads() {
        // TSK-137: the key is gone from the schema; an older file that still
        // carries it loads (serde ignores it) instead of failing every hook.
        let p: Policy = serde_json::from_str(
            r#"{"human_authorization":"none","git":{"commit_format":"warn"}}"#,
        )
        .unwrap();
        assert_eq!(p.git.commit_format, PolicyLevel::Warn);
    }

    #[test]
    fn test_load_effective_armed_is_strict() {
        let dir = tempfile::tempdir().unwrap();
        let (policy, armed) = Policy::load_effective(dir.path()).unwrap();
        assert!(armed);
        assert_eq!(policy.git.commit_to_protected, PolicyLevel::Block);
    }

    /// Make a real one-commit git repo at `dir` and write a project.toml with
    /// the given `policy_armed` value.
    fn committed_repo_with_armed(dir: &Path, armed: bool) {
        let run = |args: &[&str]| {
            let ok = crate::git::command()
                .args(args)
                .current_dir(dir)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_SYSTEM", "/dev/null")
                .output()
                .expect("git runs")
                .status
                .success();
            assert!(ok, "git {args:?}");
        };
        run(&["init", "-b", "main"]);
        run(&["config", "user.email", "t@example.com"]);
        run(&["config", "user.name", "t"]);
        std::fs::write(dir.join("base.txt"), "base\n").unwrap();
        run(&["add", "."]);
        run(&["commit", "-m", "chore: init"]);
        let cf = dir.join(".codeflow");
        std::fs::create_dir_all(&cf).unwrap();
        std::fs::write(
            cf.join("project.toml"),
            format!("schema_version = 1\npolicy_armed = {armed}\n"),
        )
        .unwrap();
    }

    #[test]
    fn test_load_effective_disarm_flag_is_inert_after_first_commit() {
        // ADR-0009: policy_armed=false is not a persistent off-switch. In a
        // repo that already has a (scaffold) commit, the disarmed flag is
        // ignored and rules stay armed.
        let dir = tempfile::tempdir().unwrap();
        committed_repo_with_armed(dir.path(), false);
        let (policy, armed) = Policy::load_effective(dir.path()).unwrap();
        assert!(
            armed,
            "a committed repo is armed despite policy_armed=false"
        );
        assert_eq!(policy.git.commit_to_protected, PolicyLevel::Block);
        assert_eq!(policy.git.hook_integrity, PolicyLevel::Block);
    }

    #[test]
    fn test_load_effective_grace_only_before_first_commit() {
        // Grace is still honored in the genuine pre-scaffold-commit window: a
        // repo with an unborn HEAD (no commit yet) and policy_armed=false is
        // graced, so the first scaffold commit is not walled.
        let dir = tempfile::tempdir().unwrap();
        crate::git::command()
            .args(["init", "-b", "main"])
            .current_dir(dir.path())
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .output()
            .expect("git runs");
        let cf = dir.path().join(".codeflow");
        std::fs::create_dir_all(&cf).unwrap();
        std::fs::write(cf.join("project.toml"), "policy_armed = false\n").unwrap();
        let (policy, armed) = Policy::load_effective(dir.path()).unwrap();
        assert!(!armed, "pre-first-commit bootstrap window is graced");
        assert_eq!(policy.git.commit_to_protected, PolicyLevel::Off);
        // Secrets are never graced, even in the bootstrap window.
        assert_eq!(policy.git.secret_scan, PolicyLevel::Block);
    }

    #[test]
    fn test_hook_integrity_default_block_and_suspended_by_grace() {
        assert_eq!(GitPolicy::default().hook_integrity, PolicyLevel::Block);
        let mut g = GitPolicy::default();
        g.suspend_for_bootstrap();
        assert_eq!(g.hook_integrity, PolicyLevel::Off);
    }

    #[test]
    fn test_conflict_markers_default_block_and_suspended_by_grace() {
        // TSK-170 AC-5.
        assert_eq!(GitPolicy::default().conflict_markers, PolicyLevel::Block);
        let mut g = GitPolicy::default();
        g.suspend_for_bootstrap();
        assert_eq!(g.conflict_markers, PolicyLevel::Off);
        let shipped: serde_json::Value =
            serde_json::from_str(include_str!("../../../../assets/base/policy.json")).unwrap();
        assert_eq!(shipped["git"]["conflict_markers"], "block");
    }

    #[test]
    fn test_default_base_branch_skips_globs() {
        let g = GitPolicy {
            protected_branches: vec!["release/*".into(), "main".into()],
            ..GitPolicy::default()
        };
        assert_eq!(g.default_base_branch(), Some("main"));
    }
}
