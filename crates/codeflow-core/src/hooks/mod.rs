//! The v2 hook plane (charter §3.3; harness parity ADR-0008): the custom hooks.
//!
//! | Hook | Event | Module |
//! |---|---|---|
//! | `git-guard` | `PreToolUse` (Bash/PowerShell) | [`git_guard`] |
//! | `exec-guard` | `PreToolUse` (Bash/PowerShell) | [`exec_guard`] |
//! | `session-orient` | `SessionStart` | [`orient`], [`guidance`] after compaction or resume |
//! | `prompt-reminder` | `UserPromptSubmit` | [`guidance`] |
//! | `session-summary` | `SessionEnd` | [`session_summary`] |
//! | `delegate-turn` | `Stop` / `StopFailure` | [`delegate_turn`] |
//! | git-hook shims | pre-commit / commit-msg / pre-merge-commit / reference-transaction / pre-push | [`git_hook`] |
//!
//! The two `PreToolUse` guards share a lenient payload contract (`tool_name`,
//! `tool_input.command`, `cwd`) that is byte-compatible with the Codex hooks
//! engine, so the same `codeflow hook <guard>` binaries can bind an interactive
//! Codex session via `.codex/hooks.json` and a Grok Build session via
//! `.grok/hooks/codeflow.json` as well as Claude. (Headless `codex exec` /
//! `grok -p` do not invoke project `PreToolUse` hooks, so those invocations
//! are not work-session lanes — ADR-0008.)
//!
//! `session-orient` is likewise wired for Codex `SessionStart` (ADR-0013): the
//! same plain-text handler, so an interactive Codex session opens with the
//! orientation digest and re-orients after a compaction (`source=compact`).
//!
//! All enforcement levels are read from `.codeflow/policy.json` (charter D7:
//! policy in config, not code) via [`policy::Policy`]; nothing is hardcoded.
//! Every blocking message names the violated policy rule and the sanctioned
//! path (charter §6.2).

pub mod adoption;
mod agent_transport;
pub mod conflict_markers;
pub mod copied_run;
pub mod delegate_turn;
pub mod edit_guard;
pub mod exec_guard;
pub mod git_discard;
pub mod git_guard;
pub mod git_hook;
pub(crate) mod git_target;
pub mod gitleaks;
pub mod guard_deadline;
pub mod guidance;
pub mod landed_policy;
pub mod limits;
pub mod orient;
pub mod other_checkout;
pub mod path_policy;
pub mod policy;
pub mod policy_schema;
pub mod ref_authority;
pub mod repo;
pub mod sandbox_state;
pub mod scan;
pub mod session_summary;
pub mod source_identity;
pub mod standards;

pub use policy::{GitPolicy, GuidanceSection, Policy, PolicyLevel, SecuritySection};
pub use repo::RepoInfo;

use crate::remedy::Remedy;

/// Environment variable carrying the `codeflow integrate` gate-context token
/// (charter §6.2, D9). When set, the sanctioned local merge path is active
/// and protected-branch commit/push checks step aside. It is a discipline
/// aid, not a security boundary (charter §15) — CI + remote protection are
/// the hard line.
pub const INTEGRATE_TOKEN_ENV: &str = "CODEFLOW_INTEGRATE_TOKEN";

/// Environment variable a **human** exports to override the git layer's
/// protected-branch rules from their own terminal (ADR-0007):
/// `CODEFLOW_HUMAN_OVERRIDE=1` lets a person commit, merge or fast-forward
/// push on a protected branch, such as the first push of `main` to an empty
/// remote. Force pushes, deletions and the secret checks never step aside.
///
/// HUMAN-ONLY by contract: it is honored **only** by the git-client hook
/// plane (which cannot tell who invoked git), never by the Claude `git-guard`
/// layer — an agent does not get to claim humanity. The git-guard actively
/// blocks any in-session attempt to set this (or [`INTEGRATE_TOKEN_ENV`]):
/// setting an override token from inside a session is bypass, not override.
pub const HUMAN_OVERRIDE_ENV: &str = "CODEFLOW_HUMAN_OVERRIDE";

/// A single policy violation found by a hook plane.
#[derive(Debug, Clone)]
pub struct Violation {
    /// Stable rule identifier. Policy-backed rules are dotted paths into
    /// `policy.json` (for example `git.push_to_protected`); lifecycle
    /// invariants use their own namespace.
    pub rule: String,
    /// Enforcement level the policy assigns this rule (block or warn).
    pub level: PolicyLevel,
    /// Human-readable explanation of what was attempted.
    pub message: String,
    /// The sanctioned path: what to do instead. A violation that can print
    /// at warn names the step that clears it (R-80).
    pub remedy: Remedy,
    /// An always-blocking rule: it has no level to lower (R-80).
    pub level_fixed: bool,
    /// A refusal that a rule of form at `block` causes under another rule's
    /// id, so it names [`LIGHTER_RULES_COMMAND`] too.
    pub of_form: bool,
}

impl Violation {
    /// Build a violation for `rule` at `level`, with a catalogued remedy.
    #[must_use]
    pub fn new(rule: &str, level: PolicyLevel, message: String, remedy: Remedy) -> Self {
        Self {
            rule: rule.to_string(),
            level,
            message,
            remedy,
            level_fixed: false,
            of_form: false,
        }
    }

    /// Mark a refusal that a rule of form at `block` causes under another
    /// rule's id. Its level stays as it is.
    #[must_use]
    pub fn by_a_rule_of_form(mut self) -> Self {
        self.of_form = true;
        self
    }

    /// Build a violation of an always-blocking rule (R-80). It never prints
    /// as a warning, so its sanctioned path may be any text.
    #[must_use]
    pub fn always_blocking(rule: &str, message: String, sanctioned: &str) -> Self {
        Self {
            level_fixed: true,
            ..Self::new(
                rule,
                PolicyLevel::Block,
                message,
                Remedy::sanctioned(sanctioned),
            )
        }
    }

    /// The level this finding prints at when a plane whose own rule is
    /// `running` runs its check (R-80): an effective `block` keeps its level
    /// (whether fixed, non-adjustable, configured, or default), while a
    /// `warn` finding lowers under an inactive running plane (`off` or
    /// `allow`). Required footers keep their own pre-push rule
    /// ([`Self::footer_level_under`]).
    #[must_use]
    pub fn level_under(
        &self,
        running: PolicyLevel,
        raw: &Result<Option<serde_json::Value>, String>,
    ) -> PolicyLevel {
        if self.level_fixed {
            return self.level;
        }
        if self.rule == REQUIRED_FOOTERS_RULE {
            return self.footer_level_under(running, raw);
        }
        if self.level == PolicyLevel::Block || adjustable_key(&self.rule).is_none() {
            return self.level;
        }
        self.level.lower(running)
    }

    /// [`level_under`](Self::level_under) for a missing required footer: the
    /// level it had there before 4.3.0, when it was a finding of
    /// `commit_body`. A push also carries commits made before the footer was
    /// required, so `commit_format` makes it no stricter there.
    fn footer_level_under(
        &self,
        running: PolicyLevel,
        raw: &Result<Option<serde_json::Value>, String>,
    ) -> PolicyLevel {
        let Ok(raw) = raw else {
            return self.level;
        };
        let set = raw
            .as_ref()
            .and_then(|value| value.get("git")?.get("commit_body"))
            .and_then(|level| serde_json::from_value(level.clone()).ok());
        match set {
            Some(PolicyLevel::Block) => self.level,
            Some(level) => self.level.lower(level).lower(running),
            None => self.level.lower(running),
        }
    }

    /// For a refusal by a rule of form, the line that names the command which
    /// lets these rules warn; empty for every other finding.
    fn lighter(&self) -> String {
        let own_level = !self.level_fixed
            && adjustable_key(&self.rule)
                .is_some_and(|key| RULES_OF_FORM.iter().any(|(form, _)| *form == key));
        if self.level == PolicyLevel::Block && (self.of_form || own_level) {
            format!(
                "\n  lighter: this is a rule of form, and the project's policy sets it to block; a person can let all of them warn with `{LIGHTER_RULES_COMMAND}`, which counts for a pull request once the policy file is on its target branch, and for the hooks once it is on the default branch"
            )
        } else {
            String::new()
        }
    }

    /// Render the violation for stderr, prefixed with the emitting plane
    /// (e.g. `git-guard`, `pre-commit`).
    #[must_use]
    pub fn render(&self, plane: &str) -> String {
        let verdict = match self.level {
            PolicyLevel::Block => "BLOCKED",
            PolicyLevel::Warn => "warning",
            PolicyLevel::Allow | PolicyLevel::Off => "note",
        };
        format!(
            "codeflow {plane}: {verdict} — policy rule {rule} ({level})\n  {msg}\n  sanctioned: {remedy}{lighter}\n  policy file: .codeflow/policy.json",
            lighter = self.lighter(),
            rule = self.rule,
            level = self.level,
            // A message can quote a name or content a remote supplied.
            msg = crate::git::display_message(&self.message),
            remedy = crate::git::display_message(&self.remedy),
        )
    }

    /// Render a finding that has no policy key and names the authority that
    /// judges it, for a rule that is neither a policy rule nor a lifecycle
    /// invariant.
    #[must_use]
    pub fn render_with_authority(&self, plane: &str, authority: &str) -> String {
        let verdict = match self.level {
            PolicyLevel::Block => "BLOCKED",
            PolicyLevel::Warn => "warning",
            PolicyLevel::Allow | PolicyLevel::Off => "note",
        };
        format!(
            "codeflow {plane}: {verdict} — {rule} ({level})\n  {msg}\n  sanctioned: {remedy}\n  authority: {authority}",
            rule = self.rule,
            level = self.level,
            msg = crate::git::display_message(&self.message),
            remedy = crate::git::display_message(&self.remedy),
        )
    }

    /// Render a non-configurable lifecycle invariant without falsely
    /// attributing it to `policy.json`.
    #[must_use]
    pub fn render_invariant(&self, plane: &str, authority: &str) -> String {
        let verdict = match self.level {
            PolicyLevel::Block => "BLOCKED",
            PolicyLevel::Warn => "warning",
            PolicyLevel::Allow | PolicyLevel::Off => "note",
        };
        format!(
            "codeflow {plane}: {verdict} — lifecycle invariant {rule} ({level})\n  {msg}\n  sanctioned: {remedy}{lighter}\n  authority: {authority}",
            lighter = self.lighter(),
            rule = self.rule,
            level = self.level,
            msg = crate::git::display_message(&self.message),
            remedy = crate::git::display_message(&self.remedy),
        )
    }
}

/// The `git` rules whose levels enclosing planes cannot lower (R-80):
/// secret and path scans (the gitleaks engine finding included: it prints at
/// the `secret_scan` level and has no key of its own), protected branches and
/// hook integrity.
const ALWAYS_BLOCKING_GIT: &[&str] = &[
    "secret_scan",
    "secret_scan_engine",
    "path_policy",
    "commit_to_protected",
    "push_to_protected",
    "merge_to_protected",
    "force_push_protected",
    "delete_protected",
    "local_ref_protection",
    "hook_integrity",
];

/// The level keys of the `git` policy: every field of
/// [`policy::GitPolicy`] that holds a [`PolicyLevel`].
pub const LEVEL_KEYS: &[&str] = &[
    "commit_to_protected",
    "push_to_protected",
    "force_push_protected",
    "force_push_unprotected",
    "delete_protected",
    "hard_reset_protected",
    "merge_to_protected",
    "pr_merge_to_protected",
    "local_ref_protection",
    "hook_integrity",
    "root_checkout_commits",
    "commit_format",
    "commit_length",
    "commit_body",
    "commit_ticket_required",
    "ai_attribution",
    "commit_emoji",
    "policy_characters",
    "pr_sections",
    "pr_release_impact",
    "pr_summary",
    "pr_one_task",
    "work_records",
    "work_planning",
    "branch_naming",
    "secret_scan",
    "path_policy",
    "conflict_markers",
    "changelog_standard",
    "test_gate_on_push",
    "security_review",
    "dep_audit",
    "discard_uncommitted",
    "other_checkout_writes",
];

/// The rules of form, by their `git` level key and in words (ADR-0020, notes
/// of 2026-12-23 and 2026-12-24). They warn by default; an existing project
/// keeps the `block` in its policy file until somebody runs
/// [`LIGHTER_RULES_COMMAND`].
pub const RULES_OF_FORM: &[(&str, &str)] = &[
    ("commit_length", "length of the commit title"),
    ("commit_body", "shape and length of the commit body"),
    ("branch_naming", "branch name"),
    ("pr_sections", "sections of a pull request"),
    ("pr_summary", "shape of the Summary"),
    ("pr_one_task", "one task for each pull request"),
    ("work_planning", "planning order"),
];

/// The command that moves every rule of form a policy file sets to `block`
/// to `warn`.
pub const LIGHTER_RULES_COMMAND: &str = "codeflow update --lighter-rules";

/// The rules whose level is set by a key of another name.
const RULE_KEYS: &[(&str, &str)] = &[
    ("git.commit_ticket", "commit_ticket_required"),
    ("work.acceptance_binding", "work_records"),
    ("work.journey_criterion", "work_records"),
    ("work.valid_graph", "work_planning"),
    ("work.stable_planning_anchor", "work_planning"),
    ("work.task_record", "work_planning"),
    ("work.one_task", "pr_one_task"),
];

/// The rule id of a commit that lacks a footer from
/// `git.commit_required_footers`. Its level comes from two keys
/// ([`GitPolicy::commit_footer_level`]).
pub const REQUIRED_FOOTERS_RULE: &str = "git.commit_required_footers";

/// The `git` policy key that sets `rule`'s level, when an adopter may adjust
/// it (the Adjustable column of R-80); `None` for a rule with a fixed level,
/// and for any rule without a level key, which then keeps its level.
#[must_use]
pub fn adjustable_key(rule: &str) -> Option<&'static str> {
    if let Some((_, key)) = RULE_KEYS.iter().find(|(named, _)| *named == rule) {
        return Some(key);
    }
    let key = rule.strip_prefix("git.")?;
    if ALWAYS_BLOCKING_GIT.contains(&key) {
        return None;
    }
    LEVEL_KEYS
        .iter()
        .copied()
        .find(|level_key| *level_key == key)
}

/// The namespaces of the rule ids a check can name: the policy sections
/// (`git`, `security`, `release`), the lifecycle invariants (`work`) and
/// the id registry (`registry`).
const RULE_NAMESPACES: &[&str] = &["git", "work", "registry", "release", "security"];

/// `true` when `text` has the form of a rule id: a known namespace, a dot,
/// then lower-case words joined by `_`, at most 64 bytes. A reader of
/// another process's output keeps only such ids, so text a check quoted
/// from the operation (a commit subject, a path) is never taken for a rule
/// (TSK-149).
#[must_use]
pub fn is_rule_id(text: &str) -> bool {
    let Some((namespace, name)) = text.split_once('.') else {
        return false;
    };
    text.len() <= 64
        && RULE_NAMESPACES.contains(&namespace)
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// `true` when any violation in the slice is at block level.
#[must_use]
pub fn any_blocking(violations: &[Violation]) -> bool {
    violations.iter().any(|v| v.level == PolicyLevel::Block)
}

/// Current UTC time as an RFC 3339 string (second precision).
///
/// Hand-rolled from `SystemTime` so the hook plane needs no clock dependency;
/// uses the standard civil-from-days algorithm.
#[must_use]
pub fn rfc3339_utc_now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    rfc3339_from_unix(secs)
}

/// Format a unix timestamp (seconds) as RFC 3339 UTC.
#[must_use]
#[allow(
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::many_single_char_names
)]
pub fn rfc3339_from_unix(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (h, m, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);

    // Civil-from-days (Howard Hinnant's algorithm), epoch 1970-01-01.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mth = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if mth <= 2 { y + 1 } else { y };

    format!("{y:04}-{mth:02}-{d:02}T{h:02}:{m:02}:{s:02}Z")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finding(rule: &str, level: PolicyLevel) -> Violation {
        Violation::new(
            rule,
            level,
            "m".into(),
            crate::remedy::COMMIT_BLANK_LINE.remedy(),
        )
    }

    #[test]
    fn a_rule_id_is_a_known_namespace_and_one_lower_case_name() {
        for id in [
            "git.commit_format",
            "git.test_gate_on_push",
            "work.acceptance_binding",
            "registry.sync",
            "security.dangerous_commands",
        ] {
            assert!(is_rule_id(id), "{id}");
        }
        for text in [
            "SYNTHETIC_CONTENT_CANARY",
            "git.",
            "git.Commit",
            "git.a.b",
            "src/secret.rs",
            "other.rule",
            "git.x y",
            "ghp_token.value",
        ] {
            assert!(!is_rule_id(text), "{text}");
        }
        assert!(!is_rule_id(&format!("git.{}", "a".repeat(64))));
    }

    #[test]
    fn a_running_plane_keeps_effective_blocks_and_lowers_only_warnings_when_inactive() {
        // SPC-013 R-80, TSK-147 AC-2: effective blocks stay blocks at push
        // even when the push gate warns or is off, whether configured or
        // inherited from built-in defaults.
        let none: Result<Option<serde_json::Value>, String> = Ok(None);
        let emoji_block = Ok(Some(serde_json::json!({"git": {"commit_emoji": "block"}})));
        let format = finding("git.commit_format", PolicyLevel::Block);
        assert_eq!(
            format.level_under(PolicyLevel::Warn, &none),
            PolicyLevel::Block
        );
        assert_eq!(
            format.level_under(PolicyLevel::Off, &none),
            PolicyLevel::Block
        );
        assert_eq!(
            format.level_under(PolicyLevel::Block, &none),
            PolicyLevel::Block
        );
        // A warning never rises to the running plane's block, stays warn at
        // warn, and drops to off when the running plane is off.
        let warned = finding("git.commit_format", PolicyLevel::Warn);
        assert_eq!(
            warned.level_under(PolicyLevel::Block, &none),
            PolicyLevel::Warn
        );
        assert_eq!(
            warned.level_under(PolicyLevel::Warn, &none),
            PolicyLevel::Warn
        );
        assert_eq!(
            warned.level_under(PolicyLevel::Off, &none),
            PolicyLevel::Off
        );
        // Configured and default blocks both keep their level.
        let emoji = finding("git.commit_emoji", PolicyLevel::Block);
        assert_eq!(
            emoji.level_under(PolicyLevel::Warn, &emoji_block),
            PolicyLevel::Block
        );
        assert_eq!(
            emoji.level_under(PolicyLevel::Warn, &none),
            PolicyLevel::Block
        );
        // Unreadable provenance keeps block too.
        let unreadable = Err("bad json".to_string());
        assert_eq!(
            emoji.level_under(PolicyLevel::Warn, &unreadable),
            PolicyLevel::Block
        );
        // Always-blocking and non-adjustable rules keep their level.
        for rule in [
            "git.secret_scan",
            "git.path_policy",
            "git.push_to_protected",
            "work.id_registry",
        ] {
            let kept = finding(rule, PolicyLevel::Block);
            assert_eq!(
                kept.level_under(PolicyLevel::Warn, &none),
                PolicyLevel::Block,
                "{rule}"
            );
        }
        let fixed = Violation::always_blocking("work.records", "m".into(), "s");
        assert_eq!(
            fixed.level_under(PolicyLevel::Warn, &none),
            PolicyLevel::Block
        );
        // The work levels are adjustable through their own keys.
        assert_eq!(
            adjustable_key("work.journey_criterion"),
            Some("work_records")
        );
        assert_eq!(adjustable_key("work.valid_graph"), Some("work_planning"));
        assert_eq!(adjustable_key("work.classification"), None);
        // A rule named apart from its key reads that key (TSK-147 F1), and
        // a rule with no level key is not adjustable.
        assert_eq!(
            adjustable_key("git.commit_ticket"),
            Some("commit_ticket_required")
        );
        assert_eq!(adjustable_key("git.breaking_watch_paths"), None);
        let raw = Ok(Some(
            serde_json::json!({"git": {"commit_ticket_required": "block"}}),
        ));
        assert_eq!(
            finding("git.commit_ticket", PolicyLevel::Block).level_under(PolicyLevel::Warn, &raw),
            PolicyLevel::Block
        );
    }

    #[test]
    fn the_level_keys_are_every_level_field_of_the_git_policy() {
        let defaults = serde_json::to_value(policy::GitPolicy::default()).unwrap();
        let fields: std::collections::BTreeSet<&str> = defaults
            .as_object()
            .unwrap()
            .iter()
            .filter(|(key, value)| {
                // A level field holds a level and refuses a string that is
                // not one; a plain string field (such as `direct_changes`)
                // takes it.
                if serde_json::from_value::<PolicyLevel>((*value).clone()).is_err() {
                    return false;
                }
                let mut probe = defaults.clone();
                probe[key.as_str()] = "not-a-level".into();
                serde_json::from_value::<policy::GitPolicy>(probe).is_err()
            })
            .map(|(key, _)| key.as_str())
            .collect();
        let listed: std::collections::BTreeSet<&str> = LEVEL_KEYS.iter().copied().collect();
        assert_eq!(listed, fields);
        for (_, key) in RULE_KEYS {
            assert!(LEVEL_KEYS.contains(key), "{key}");
        }
    }

    #[test]
    fn test_rfc3339_epoch() {
        assert_eq!(rfc3339_from_unix(0), "1970-01-01T00:00:00Z");
    }

    #[test]
    fn test_rfc3339_known_timestamp() {
        // 2026-06-12T00:00:00Z == 1781222400
        assert_eq!(rfc3339_from_unix(1_781_222_400), "2026-06-12T00:00:00Z");
    }

    #[test]
    fn test_rfc3339_leap_year_day() {
        // 2024-02-29T12:30:45Z == 1709209845
        assert_eq!(rfc3339_from_unix(1_709_209_845), "2024-02-29T12:30:45Z");
    }

    #[test]
    fn test_rfc3339_now_shape() {
        let now = rfc3339_utc_now();
        assert_eq!(now.len(), 20);
        assert!(now.ends_with('Z'));
        assert_eq!(&now[4..5], "-");
    }

    #[test]
    fn test_violation_render_names_rule_and_remedy() {
        let v = Violation::new(
            "git.push_to_protected",
            PolicyLevel::Block,
            "direct push to protected branch 'main'".into(),
            crate::remedy::PROTECTED_BRANCH.remedy(),
        );
        let out = v.render("git-guard");
        assert!(out.contains("BLOCKED"));
        assert!(out.contains("git.push_to_protected"));
        assert!(out.contains("codeflow integrate"));
        assert!(out.contains(".codeflow/policy.json"));
    }

    #[test]
    fn test_violation_render_warn() {
        let v = Violation::new(
            "git.commit_format",
            PolicyLevel::Warn,
            "bad subject".into(),
            crate::remedy::COMMIT_BLANK_LINE.remedy(),
        );
        assert!(v.render("commit-msg").contains("warning"));
    }

    /// Every rule of form is an adjustable level key, and only its refusal
    /// names the command that lets it warn.
    #[test]
    fn only_a_refusal_by_a_rule_of_form_names_the_lighter_command() {
        for (key, _) in RULES_OF_FORM {
            assert!(LEVEL_KEYS.contains(key), "{key}");
            let rule = format!("git.{key}");
            let refused = finding(&rule, PolicyLevel::Block);
            assert!(
                refused.render("ci").contains(LIGHTER_RULES_COMMAND),
                "{key}"
            );
            let noted = finding(&rule, PolicyLevel::Warn);
            assert!(!noted.render("ci").contains(LIGHTER_RULES_COMMAND), "{key}");
        }
        let planned = finding("work.stable_planning_anchor", PolicyLevel::Block);
        assert!(planned
            .render_invariant("ci", "records")
            .contains(LIGHTER_RULES_COMMAND));
        for other in [
            "git.commit_format",
            "git.secret_scan",
            "work.tracking_state",
        ] {
            let refused = finding(other, PolicyLevel::Block);
            assert!(
                !refused.render("ci").contains(LIGHTER_RULES_COMMAND),
                "{other}"
            );
        }
    }

    #[test]
    fn test_any_blocking() {
        let warn = Violation::new(
            "r",
            PolicyLevel::Warn,
            String::new(),
            crate::remedy::COMMIT_BLANK_LINE.remedy(),
        );
        let block = Violation::always_blocking("r", String::new(), "");
        assert!(!any_blocking(std::slice::from_ref(&warn)));
        assert!(any_blocking(&[warn, block]));
        assert!(!any_blocking(&[]));
    }
}
