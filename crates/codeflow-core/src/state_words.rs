//! The words for the states of work: one key for programs, one label for
//! people.
//!
//! The words live in `state_words.json` beside this file, and nowhere else.
//! It is plain JSON so that a page or a board can read the same file. Text
//! output prints the label; JSON output, record files and command arguments
//! keep the key.

use std::sync::OnceLock;

use serde::Deserialize;

const WORDS_JSON: &str = include_str!("state_words.json");

/// One state: the key programs use and the label people read.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateWord {
    pub key: String,
    pub label: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Words {
    words: Vec<StateWord>,
}

/// Every state word, in the order of the file.
///
/// # Panics
///
/// When the embedded file is not valid, which the unit tests rule out.
#[must_use]
pub fn all() -> &'static [StateWord] {
    static WORDS: OnceLock<Vec<StateWord>> = OnceLock::new();
    WORDS.get_or_init(|| {
        serde_json::from_str::<Words>(WORDS_JSON)
            .expect("state_words.json is embedded and tested")
            .words
    })
}

/// The label for `key`, or the key itself when the file has no such state.
#[must_use]
pub fn label(key: &str) -> &str {
    all()
        .iter()
        .find(|word| word.key == key)
        .map_or(key, |word| word.label.as_str())
}

/// The label for the `status` field of a record file. A record says
/// `in_progress` for the state whose key is `active`. A status without a
/// label, such as `todo`, is shown as the record writes it.
#[must_use]
pub fn record_label(status: &str) -> &str {
    match status {
        "in_progress" => label("active"),
        other => label(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn the_file_holds_one_label_for_each_key() {
        let words: Vec<(&str, &str)> = all()
            .iter()
            .map(|word| (word.key.as_str(), word.label.as_str()))
            .collect();
        assert_eq!(
            words,
            [
                ("ready", "Ready"),
                ("active", "In progress"),
                ("waiting", "Waiting"),
                ("blocked", "Blocked"),
                ("landed", "Merged, not closed"),
                ("complete", "Done"),
                ("cancelled", "Cancelled"),
                ("superseded", "Replaced"),
                ("invalid", "Record error"),
                ("unclassified", "Not read"),
                ("review", "In review"),
                ("passed", "Passed"),
                ("failed", "Check failed"),
                ("session-working", "Working"),
                ("session-reading", "Reading"),
                ("session-needs-you", "Waits for you"),
            ]
        );
        let keys: BTreeSet<_> = words.iter().map(|(key, _)| key).collect();
        let labels: BTreeSet<_> = words.iter().map(|(_, label)| label).collect();
        assert_eq!(keys.len(), words.len(), "a key is listed twice");
        assert_eq!(labels.len(), words.len(), "two states share a label");
    }

    #[test]
    fn a_record_status_reads_as_the_state_it_means() {
        assert_eq!(record_label("in_progress"), "In progress");
        assert_eq!(record_label("complete"), "Done");
        assert_eq!(record_label("blocked"), "Blocked");
        assert_eq!(record_label("cancelled"), "Cancelled");
        // The table gives these no label, so the record's own word stays.
        assert_eq!(record_label("todo"), "todo");
        assert_eq!(record_label("planning"), "planning");
    }
}
