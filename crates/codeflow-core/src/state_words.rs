//! The words and signs for the states of work: one key for programs, one
//! cf-ui sign and label for people.
//!
//! All words and signs come from the embedded `cf-states/1` (`states.json`)
//! and `cf-terminal/1` (`terminal.json`) contracts in [`crate::terminal`],
//! pinned to `ui/look/` by `crates/codeflow-core/tests/terminal_contract.rs`.
//! Text output prints the contract sign and word; JSON output, record files,
//! and command arguments keep the key. Any unmapped key resolves to
//! [`Sign::Unknown`] (`? Unknown`).

use std::sync::OnceLock;

use crate::terminal::{states_contract, Sign};

/// One state: the key programs use, its cf-ui sign, and the label people read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateWord {
    pub key: String,
    pub sign: Sign,
    pub label: String,
}

fn state_label(state_key: &str) -> &'static str {
    states_contract()
        .states
        .get(state_key)
        .map_or_else(|| Sign::Unknown.word(), |spec| spec.label.as_str())
}

fn state_entry(state_key: &str) -> (Sign, &'static str) {
    match states_contract().states.get(state_key) {
        Some(spec) => (Sign::by_key(&spec.mark), spec.label.as_str()),
        None => (Sign::Unknown, Sign::Unknown.word()),
    }
}

/// The cf-ui sign and contract label for a program state key.
///
/// Accepts both `codeflow` readiness/session keys (`ready`, `active`,
/// `waiting`, `blocked`, `landed`, `complete`, `cancelled`, `superseded`,
/// `invalid`, `unclassified`, `review`, `passed`, `failed`,
/// `session-working`, `session-reading`, `session-needs-you`) and canonical
/// `cf-states/1` keys (`to-do`, `in-progress`, `on-hold`, `needs-review`,
/// `ready-to-merge`, `merged`, `done`, `done-merge-not-recorded`, `unknown`,
/// `received`, `reported`, `saved`, `applied`, `expired`, `deprecated`).
/// Any unmapped key returns `(Sign::Unknown, "Unknown")`.
#[must_use]
pub fn sign_and_label(key: &str) -> (Sign, &'static str) {
    match key {
        "ready" => state_entry("to-do"),
        "active" => state_entry("in-progress"),
        "waiting" => (Sign::Waiting, Sign::Waiting.word()),
        "blocked" => state_entry("on-hold"),
        "landed" => state_entry("merged"),
        "complete" => state_entry("done"),
        "cancelled" => state_entry("cancelled"),
        "superseded" => (Sign::Inactive, "Superseded"),
        "invalid" => (Sign::Failed, "Record error"),
        "failed" => (Sign::Failed, Sign::Failed.word()),
        "unclassified" => state_entry("unknown"),
        "review" => state_entry("needs-review"),
        "passed" => (Sign::Approved, "Passed"),
        "session-working" | "session-reading" => (Sign::Running, Sign::Running.word()),
        "session-needs-you" => (Sign::NeedsYou, Sign::NeedsYou.word()),
        canonical if states_contract().states.contains_key(canonical) => state_entry(canonical),
        _ => (Sign::Unknown, state_label("unknown")),
    }
}

/// The cf-ui sign and label for a record frontmatter `status` field.
///
/// Uses a word from `states.json` where the record genuinely represents that
/// state, and keeps the record's own word beside a fitting sign where the
/// status means something distinct (such as spec `draft`/`implemented`,
/// feedback `placed`/`declined`/`superseded`, or follow-up `open`/`closed`/
/// `dropped`). Any unknown status returns `(Sign::Unknown, "Unknown")`.
#[must_use]
pub fn record_sign_and_label(status: &str) -> (Sign, &'static str) {
    match status {
        "todo" | "to_do" | "to-do" | "queued" | "triaged" => state_entry("to-do"),
        "planning" => (Sign::Planned, Sign::Planned.word()),
        "draft" => (Sign::Planned, "draft"),
        "in_progress" | "in-progress" | "active" | "dispatched" => state_entry("in-progress"),
        "blocked" | "on_hold" | "on-hold" => state_entry("on-hold"),
        "needs_review" | "needs-review" | "review" => state_entry("needs-review"),
        "ready_to_merge" | "ready-to-merge" => state_entry("ready-to-merge"),
        "merged" | "landed" => state_entry("merged"),
        "complete" | "done" => state_entry("done"),
        "implemented" => (Sign::Done, "implemented"),
        "shipped" => (Sign::Done, "shipped"),
        "building" => (Sign::InProgress, "building"),
        "approved" => (Sign::Approved, Sign::Approved.word()),
        "cancelled" => state_entry("cancelled"),
        "archived" => (Sign::Inactive, "archived"),
        "superseded" => (Sign::Inactive, "superseded"),
        "deprecated" => state_entry("deprecated"),
        "received" => state_entry("received"),
        "placed" => (Sign::ToDo, "placed"),
        "open" => (Sign::ToDo, "open"),
        "closed" => (Sign::Done, "closed"),
        "declined" => (Sign::Inactive, "declined"),
        "dropped" => (Sign::Inactive, "dropped"),
        "reported" => state_entry("reported"),
        "saved" => state_entry("saved"),
        "applied" => state_entry("applied"),
        "expired" => state_entry("expired"),
        "not_proven" | "done-merge-not-recorded" => state_entry("done-merge-not-recorded"),
        other => sign_and_label(other),
    }
}

/// Every `codeflow` program state word, backed by `states.json` and
/// `terminal.json`.
#[must_use]
pub fn all() -> &'static [StateWord] {
    static WORDS: OnceLock<Vec<StateWord>> = OnceLock::new();
    WORDS.get_or_init(|| {
        const KEYS: &[&str] = &[
            "ready",
            "active",
            "waiting",
            "blocked",
            "landed",
            "complete",
            "cancelled",
            "superseded",
            "invalid",
            "unclassified",
            "review",
            "passed",
            "failed",
            "session-working",
            "session-reading",
            "session-needs-you",
        ];
        KEYS.iter()
            .map(|&key| {
                let (sign, label) = sign_and_label(key);
                StateWord {
                    key: key.to_string(),
                    sign,
                    label: label.to_string(),
                }
            })
            .collect()
    })
}

/// The contract label for `key`, or `"Unknown"` when the contract has no
/// such state.
#[must_use]
pub fn label(key: &str) -> &'static str {
    sign_and_label(key).1
}

/// The contract label for the `status` field of a record file, or `"Unknown"`
/// for an unrecognized status.
#[must_use]
pub fn record_label(status: &str) -> &'static str {
    record_sign_and_label(status).1
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn program_keys_resolve_to_cf_ui_contract_words() {
        let words: Vec<(&str, &str)> = all()
            .iter()
            .map(|word| (word.key.as_str(), word.label.as_str()))
            .collect();
        assert_eq!(
            words,
            [
                ("ready", "To do"),
                ("active", "In progress"),
                ("waiting", "Waiting for others"),
                ("blocked", "On hold"),
                ("landed", "Merged"),
                ("complete", "Done"),
                ("cancelled", "Cancelled"),
                ("superseded", "Superseded"),
                ("invalid", "Record error"),
                ("unclassified", "Unknown"),
                ("review", "Needs review"),
                ("passed", "Passed"),
                ("failed", "Failed"),
                ("session-working", "Running"),
                ("session-reading", "Running"),
                ("session-needs-you", "Waiting for you"),
            ]
        );
        let keys: BTreeSet<_> = words.iter().map(|(key, _)| key).collect();
        assert_eq!(keys.len(), words.len(), "a key is listed twice");
    }

    #[test]
    fn record_statuses_resolve_and_unknown_falls_back_to_unknown() {
        assert_eq!(record_label("in_progress"), "In progress");
        assert_eq!(record_label("complete"), "Done");
        assert_eq!(record_label("blocked"), "On hold");
        assert_eq!(record_label("cancelled"), "Cancelled");
        assert_eq!(record_label("todo"), "To do");
        assert_eq!(record_label("planning"), "Planned");
        assert_eq!(record_label("draft"), "draft");
        assert_eq!(record_label("received"), "Received");
        assert_eq!(record_label("placed"), "placed");
        assert_eq!(record_label("declined"), "declined");
        assert_eq!(record_label("closed"), "closed");
        assert_eq!(record_label("superseded"), "superseded");
        assert_eq!(record_label("open"), "open");
        assert_eq!(record_label("dropped"), "dropped");
        assert_eq!(record_sign_and_label("mystery"), (Sign::Unknown, "Unknown"));
        assert_eq!(label("mystery"), "Unknown");
    }
}
