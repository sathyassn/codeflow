//! Work runs by order and need, never by a day of its own (TSK-1837).
//!
//! A new open task or epic gives its `## Estimate` as agent hours left and
//! the order of its tasks. A day stands there only where the user sets it,
//! or an outside party does, under `- Outside dates:` with who set it. A
//! record created before the rule is history and never warns, so no older
//! record changes its result.
//!
//! Each day is judged by itself and passes when its own source stands with
//! it. The finding is a warning: it informs and never refuses a record.
//!
//! Known limits: only a real calendar day written `YYYY-MM-DD`, with nothing
//! glued to it, and a `Milestone scenario` line are found. A weekday or a word such as "Friday" without a date is not found,
//! nor a day written another way. A day inside an HTML comment, in a heading
//! or in a release note ("released in [X.Y.Z]") is not a plan and gives no
//! warning. HTML comments are taken out first, so a heading inside one
//! neither starts nor ends the section.

use std::collections::HashMap;

use super::{get_string_field, ValidationWarning};

/// The day the rule took effect. Only a record whose `created` is on or
/// after it is judged; a missing or unreadable `created` is history.
pub(crate) const ORDER_RULE_SINCE: &str = "2026-12-27";

/// The section the rule reads, written at the start of a line.
const ESTIMATE_HEADING: &str = "## Estimate";

/// The words of giving that name who set a day, each followed by at least
/// one word: `set by <who>`, `given by <who>` and the like.
const GIVEN_BY: &[&str] = &[
    "set by",
    "given by",
    "asked for by",
    "requested by",
    "chosen by",
];

/// The user as the one who set a day: `from the user`, `the user's <day>`,
/// or `the user` with a verb of giving after it. `for the user` is no source.
const FROM_THE_USER: &str = "from the user";
const THE_USER: &str = "the user";
const THE_USER_GIVES: &[&str] = &[
    "'s",
    " wants",
    " wanted",
    " asked",
    " asks",
    " set",
    " sets",
    " gave",
    " gives",
    " chose",
    " picked",
    " requested",
];

/// In-work notes that record what happened rather than plan.
const DATED_NOTES: &[&str] = &["- Half-top:", "- Cause:"];

/// The warning for a new open record whose `## Estimate` plans by a day of
/// its own, or `None`.
pub(super) fn own_date_warning(
    data: &HashMap<String, serde_yaml::Value>,
    body: &str,
) -> Option<ValidationWarning> {
    let terminal = matches!(
        get_string_field(data, "status").as_str(),
        "complete" | "cancelled" | "archived"
    );
    if terminal || !created_since_rule(&get_string_field(data, "created")) {
        return None;
    }
    let line = planned_day(body)?;
    Some(ValidationWarning {
        field: "estimate".into(),
        message: format!(
            "the `## Estimate` plans by a day of its own (`{line}`); give the order and agent hours left; a day stands only with who set it beside it, as `set by <who>`, `given by <who>` or `the user asked`, on any estimate line, usually `- Outside dates:`"
        ),
        clearing: &crate::remedy::RECORD_OWN_DATE,
    })
}

/// Whether `created` is exactly a real `YYYY-MM-DD` day on or after the
/// rule; anything else, a malformed value included, is history.
fn created_since_rule(created: &str) -> bool {
    let day = created.trim();
    is_iso_day(day) && day >= ORDER_RULE_SINCE
}

/// The first line of the `## Estimate` section that plans by a day of its
/// own, as read with its HTML comments taken out: a milestone scenario, or a
/// line holding a day that names nobody who set it.
fn planned_day(body: &str) -> Option<String> {
    let mut inside = false;
    let mut comment = false;
    for line in body.lines() {
        let (kept, in_comment) = outside_comments(line, &mut comment);
        if in_comment {
            continue;
        }
        if kept.starts_with("## ") || kept.starts_with("# ") {
            inside = kept.trim_end() == ESTIMATE_HEADING;
            continue;
        }
        let text = kept.trim();
        if !inside || text.is_empty() || not_a_plan(text) {
            continue;
        }
        if text.starts_with("- Milestone scenario") || holds_unsourced_day(text) {
            return Some(text.to_string());
        }
    }
    None
}

/// Whether `text` holds a day that names nobody who set it. Each day is
/// judged by itself, inside its `;`-separated part: its source is the text
/// after it up to the next day, or, for the first day of a part, the text
/// before it. A source never covers another day.
fn holds_unsourced_day(text: &str) -> bool {
    text.split(';').any(|part| {
        let days = day_starts(part);
        days.iter().enumerate().any(|(index, &start)| {
            let end = days.get(index + 1).copied().unwrap_or(part.len());
            let after = &part[start + 10..end];
            let before = if index == 0 { &part[..start] } else { "" };
            !names_who_set_it(after) && !names_who_set_it(before)
        })
    })
}

/// A heading, a release note or an in-work note is no plan.
fn not_a_plan(text: &str) -> bool {
    text.starts_with('#')
        || DATED_NOTES.iter().any(|start| text.starts_with(start))
        || released_in_a_version(text)
}

/// Whether `text` says "released in [X.Y.Z]", as a release note does.
fn released_in_a_version(text: &str) -> bool {
    let lower = text.to_lowercase();
    lower.match_indices("released in [").any(|(at, found)| {
        lower[at + found.len()..]
            .split_once(']')
            .is_some_and(|(inside, _)| {
                let parts: Vec<&str> = inside.split('.').collect();
                parts.len() == 3
                    && parts
                        .iter()
                        .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
            })
    })
}

/// Whether `rest` attributes its day to who set it: a word of giving with a
/// word after it (`set by <who>`, `given by <who>`), or the user as its
/// giver (`from the user`, `the user's`, `the user asked`). A mere mention of
/// the user, such as `for the user`, attributes nothing.
fn names_who_set_it(rest: &str) -> bool {
    let lower = rest.to_lowercase();
    let given_by = GIVEN_BY.iter().any(|giving| {
        whole_phrase_tails(&lower, giving).any(|tail| {
            tail.split_whitespace()
                .next()
                .is_some_and(|word| word.chars().any(char::is_alphanumeric))
        })
    });
    let from_user = whole_phrase_tails(&lower, FROM_THE_USER).next().is_some();
    let user_gives = whole_phrase_tails(&lower, THE_USER).any(|after| {
        THE_USER_GIVES.iter().any(|verb| {
            after
                .strip_prefix(verb)
                .is_some_and(|tail| !tail.chars().next().is_some_and(char::is_alphanumeric))
        })
    });
    given_by || from_user || user_gives
}

/// The text after each place where `phrase` stands in `text` as whole
/// words: no letter or digit of any script touches it on either side.
fn whole_phrase_tails<'a>(text: &'a str, phrase: &'a str) -> impl Iterator<Item = &'a str> + 'a {
    text.match_indices(phrase).filter_map(move |(at, found)| {
        let tail = &text[at + found.len()..];
        let free_before = !text[..at]
            .chars()
            .next_back()
            .is_some_and(char::is_alphanumeric);
        let free_after = !tail.chars().next().is_some_and(char::is_alphanumeric);
        (free_before && free_after).then_some(tail)
    })
}

/// The text of `line` outside HTML comments, and whether the whole line sat
/// inside one. `comment` carries an open comment to the next line.
fn outside_comments(line: &str, comment: &mut bool) -> (String, bool) {
    let mut kept = String::new();
    let mut rest = line;
    let started_inside = *comment;
    loop {
        let marker = if *comment { "-->" } else { "<!--" };
        let Some(at) = rest.find(marker) else {
            if *comment {
                let whole = started_inside && kept.trim().is_empty();
                return (kept, whole);
            }
            kept.push_str(rest);
            return (kept, false);
        };
        if !*comment {
            kept.push_str(&rest[..at]);
        }
        rest = &rest[at + marker.len()..];
        *comment = !*comment;
    }
}

#[cfg(test)]
fn holds_iso_day(text: &str) -> bool {
    !day_starts(text).is_empty()
}

/// Where each real day in `text` starts, with nothing glued to it: no letter
/// or digit of any script, `-`, `_`, `/` or `@` touches it, and a `.` or `:`
/// before it, or one after it that a letter or digit follows, counts as glued
/// too.
fn day_starts(text: &str) -> Vec<usize> {
    let joins = |c: char| c.is_alphanumeric() || "-_/@".contains(c);
    text.char_indices()
        .map(|(at, _)| at)
        .filter(|&at| {
            let Some(day) = text.get(at..at + 10).filter(|day| is_iso_day(day)) else {
                return false;
            };
            let glued_before = text[..at]
                .chars()
                .next_back()
                .is_some_and(|c| joins(c) || ".:".contains(c));
            let mut after = text[at + day.len()..].chars();
            let glued_after = after.next().is_some_and(|next| {
                joins(next)
                    || (".:".contains(next) && after.next().is_some_and(char::is_alphanumeric))
            });
            !glued_before && !glued_after
        })
        .collect()
}

/// Whether `text` is exactly a real calendar day, `YYYY-MM-DD`.
fn is_iso_day(text: &str) -> bool {
    let bytes = text.as_bytes();
    let shaped = bytes.len() == 10
        && bytes.iter().enumerate().all(|(at, byte)| match at {
            4 | 7 => *byte == b'-',
            _ => byte.is_ascii_digit(),
        });
    if !shaped {
        return false;
    }
    let number = |range: std::ops::Range<usize>| text[range].parse::<u32>().unwrap_or(0);
    let (year, month, day) = (number(0..4), number(5..7), number(8..10));
    let leap = (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400);
    let last = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    year > 0 && (1..=last).contains(&day)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(status: &str, created: &str) -> HashMap<String, serde_yaml::Value> {
        HashMap::from([
            (
                "status".to_string(),
                serde_yaml::Value::String(status.into()),
            ),
            (
                "created".to_string(),
                serde_yaml::Value::String(created.into()),
            ),
        ])
    }

    fn body(estimate: &str) -> String {
        format!("## Description\n\nWork.\n\n## Estimate\n{estimate}\n\n## Acceptance Criteria\n\n- AC-1 (must) it works\n")
    }

    #[test]
    fn a_new_record_that_plans_by_its_own_date_is_warned() {
        for line in [
            "- Milestone scenario: 2027-01-07 from the scenario forecast",
            "- Milestone scenario: next week",
            "- Remaining: 6 agent hours, done by 2027-01-07",
        ] {
            let warned = own_date_warning(&record("todo", "2026-12-27"), &body(line));
            let warning = warned.unwrap_or_else(|| panic!("no warning for {line}"));
            assert_eq!(warning.field, "estimate");
            assert!(warning.message.contains(line), "{}", warning.message);
            assert!(
                warning.message.contains("- Outside dates:"),
                "{}",
                warning.message
            );
        }
    }

    #[test]
    fn an_old_record_with_a_milestone_date_stays_valid() {
        let milestone = body("- Milestone scenario: 2026-12-03 from the scenario forecast");
        for created in ["2026-12-26", "2026-11-05", "", "unknown"] {
            assert!(
                own_date_warning(&record("in_progress", created), &milestone).is_none(),
                "{created}"
            );
        }
    }

    #[test]
    fn an_outside_date_with_its_source_is_not_warned() {
        let estimate = "- Remaining: 6 agent hours; basis: one seat\n- Order: TSK-001, TSK-002\n- Outside dates: 2027-01-15, set by the release owner's sitting\n- Half-top: 2027-01-02 10:00 halfway";
        assert!(own_date_warning(&record("todo", "2027-01-02"), &body(estimate)).is_none());
    }

    #[test]
    fn a_closed_record_and_a_template_comment_never_warn() {
        let milestone = body("- Milestone scenario: 2027-01-07");
        for status in ["complete", "cancelled", "archived"] {
            assert!(own_date_warning(&record(status, "2027-01-02"), &milestone).is_none());
        }
        let comment = "## Description\n\n<!--\n     ## Estimate\n     - Milestone scenario: 2027-01-07\n-->\n";
        assert!(own_date_warning(&record("todo", "2027-01-02"), comment).is_none());
    }

    #[test]
    fn an_outside_date_that_names_nobody_who_set_it_is_warned() {
        for line in [
            "- Outside dates: 2027-01-15",
            "- Outside dates: 2027-01-15, the release",
        ] {
            let warned = own_date_warning(&record("todo", "2027-01-02"), &body(line));
            let warning = warned.unwrap_or_else(|| panic!("no warning for {line}"));
            assert!(
                warning.message.contains("with who set it"),
                "{}",
                warning.message
            );
        }
        for line in [
            "- Outside dates: 2027-01-15, set by the user",
            "- Outside dates: 2027-01-15, the user's sitting",
            "- Outside dates: none",
        ] {
            assert!(
                own_date_warning(&record("todo", "2027-01-02"), &body(line)).is_none(),
                "{line}"
            );
        }
    }

    #[test]
    fn a_comment_inside_the_estimate_gives_no_warning() {
        let estimate = "<!-- - Milestone scenario: 2027-01-07 -->\n<!--\n- Remaining: done by 2027-01-07\n-->\n- Remaining: 4 agent hours";
        assert!(own_date_warning(&record("todo", "2027-01-02"), &body(estimate)).is_none());
        let after = "<!-- a note --> - Remaining: done by 2027-01-07";
        assert!(own_date_warning(&record("todo", "2027-01-02"), &body(after)).is_some());
    }

    #[test]
    fn a_dated_release_note_gives_no_warning() {
        let estimate = "### [4.3.0] - 2026-12-29\n- Released in [4.3.0] on 2026-12-29\n- Remaining: 4 agent hours";
        assert!(own_date_warning(&record("todo", "2027-01-02"), &body(estimate)).is_none());
    }

    #[test]
    fn a_heading_inside_a_comment_neither_starts_nor_ends_the_section() {
        let ends = "## Estimate\n<!--\n## Notes\n-->\n- Milestone scenario: 2027-01-07\n";
        assert!(own_date_warning(&record("todo", "2027-01-02"), ends).is_some());
        let starts = "## Description\n<!--\n## Estimate\n-->\n- Milestone scenario: 2027-01-07\n";
        assert!(own_date_warning(&record("todo", "2027-01-02"), starts).is_none());
    }

    #[test]
    fn an_outside_date_needs_set_by_and_a_word_or_the_user() {
        for line in [
            "- Outside dates: 2027-01-15, set by",
            "- Outside dates: 2027-01-15, set by -",
            "- Outside dates: 2027-01-15, required by the regulator",
        ] {
            let warned = own_date_warning(&record("todo", "2027-01-02"), &body(line));
            let warning = warned.unwrap_or_else(|| panic!("no warning for {line}"));
            assert!(
                warning.message.contains("`set by <who>`"),
                "{}",
                warning.message
            );
        }
    }

    #[test]
    fn a_version_named_in_a_plan_is_no_release_note() {
        let estimate = "- Ship [4.3.0] by 2027-01-07";
        assert!(own_date_warning(&record("todo", "2027-01-02"), &body(estimate)).is_some());
    }

    /// A known limit: a weekday without a date is not found.
    #[test]
    fn a_weekday_without_a_date_is_not_found() {
        let estimate = "- Remaining: done by Friday";
        assert!(own_date_warning(&record("todo", "2027-01-02"), &body(estimate)).is_none());
    }

    #[test]
    fn a_day_elsewhere_in_the_record_is_not_the_estimate() {
        let text = "## Description\n\nRuled on 2027-01-02.\n\n## Estimate\n- Remaining: 4 agent hours\n\n## Closeout\n\n- 2027-01-03 landed\n";
        assert!(own_date_warning(&record("todo", "2027-01-02"), text).is_none());
    }

    /// Only a real calendar day with nothing glued to it counts, and a record
    /// whose `created` is malformed gets no warning.
    #[test]
    fn only_a_real_calendar_day_counts() {
        for not_a_day in [
            "by 2027-13-45",
            "by 2027-02-30",
            "by 2027-02-29",
            "by 2027-00-10",
            "build x2027-01-07",
            "build 2027-01-07x",
            "at 2027-01-07T10:00",
            "pin SPC-001@2027-01-07",
        ] {
            assert!(!holds_iso_day(not_a_day), "{not_a_day}");
            let estimate = format!("- Remaining: 4 agent hours, {not_a_day}");
            assert!(
                own_date_warning(&record("todo", "2027-01-02"), &body(&estimate)).is_none(),
                "{not_a_day}"
            );
        }
        for day in ["by 2028-02-29", "on 2027-01-07.", "(2027-12-31)"] {
            assert!(holds_iso_day(day), "{day}");
        }
        let milestone = body("- Milestone scenario: 2027-01-07");
        for created in ["2026-12-27junk", "2026-12-32", "2027-1-2"] {
            assert!(
                own_date_warning(&record("todo", created), &milestone).is_none(),
                "{created}"
            );
        }
    }

    /// Each day is judged by itself: a source covers only its own day, and a
    /// day whose source stands with it gets no warning. The warning informs
    /// only; it names the line and never refuses the record.
    #[test]
    fn each_day_is_judged_by_itself() {
        let two = "- Outside dates: 2027-01-15, set by the regulator; 2027-01-20";
        let warning = own_date_warning(&record("todo", "2027-01-02"), &body(two))
            .expect("the second day names nobody who set it");
        assert!(
            warning.message.contains("2027-01-20"),
            "{}",
            warning.message
        );
        for line in [
            "- Outside dates: 2027-01-15, set by the regulator; 2027-01-20, set by the user",
            "- Remaining: 6 agent hours; review sitting 2027-01-15, set by the release owner",
            "- Outside dates: set by the user: 2027-01-15",
        ] {
            assert!(
                own_date_warning(&record("todo", "2027-01-02"), &body(line)).is_none(),
                "{line}"
            );
        }
        let glued = "- Outside dates: 2027-01-15 and 2027-01-20, set by the user";
        assert!(
            own_date_warning(&record("todo", "2027-01-02"), &body(glued)).is_some(),
            "the first day has no source of its own"
        );
    }

    /// Only an attribution names who set a day; a mere mention of the user
    /// does not.
    #[test]
    fn only_an_attribution_names_who_set_a_day() {
        for line in [
            "- Outside dates: 2027-01-07, given by the board",
            "- Outside dates: 2027-01-07, asked for by the user",
            "- Outside dates: 2027-01-07, from the user",
            "- Outside dates: 2027-01-07, the user wants the demo then",
            "- Remaining: 4 agent hours; demo 2027-01-07, the user asked for it",
        ] {
            assert!(
                own_date_warning(&record("todo", "2027-01-02"), &body(line)).is_none(),
                "{line}"
            );
        }
        for line in [
            "- Remaining: finish the work for the user by 2027-01-07",
            "- Outside dates: 2027-01-07 for the user",
            "- Outside dates: 2027-01-07, the username field",
            "- Outside dates: 2027-01-07, reset by the job",
        ] {
            let warning = own_date_warning(&record("todo", "2027-01-02"), &body(line))
                .unwrap_or_else(|| panic!("no warning for {line}"));
            assert!(
                warning.message.contains("on any estimate line"),
                "{}",
                warning.message
            );
        }
    }

    /// Every attribution phrase stands as whole words on both sides.
    #[test]
    fn an_attribution_is_whole_words_on_both_sides() {
        for line in [
            "- Outside dates: 2027-01-07, from the username field",
            "- Outside dates: 2027-01-07, from the userbase",
            "- Outside dates: 2027-01-07, reset by the job",
            "- Outside dates: 2027-01-07, set byline",
        ] {
            assert!(
                own_date_warning(&record("todo", "2027-01-02"), &body(line)).is_some(),
                "{line}"
            );
        }
        for line in [
            "- Outside dates: 2027-01-07, from the user",
            "- Outside dates: 2027-01-07, the user's sitting",
        ] {
            assert!(
                own_date_warning(&record("todo", "2027-01-02"), &body(line)).is_none(),
                "{line}"
            );
        }
    }

    /// A letter or digit of any script glued to a day makes it no day.
    #[test]
    fn a_day_glued_to_a_letter_of_any_script_is_no_day() {
        for not_a_day in [
            "build é2027-01-07",
            "build 2027-01-07ü",
            "版2027-01-07",
            "2027-01-07٣",
        ] {
            assert!(!holds_iso_day(not_a_day), "{not_a_day}");
        }
        assert!(holds_iso_day("am 2027-01-07 fällig"));
        let estimate = "- Remaining: 4 agent hours, build é2027-01-07";
        assert!(own_date_warning(&record("todo", "2027-01-02"), &body(estimate)).is_none());
    }

    /// The warning shows the line as read, without its HTML comment.
    #[test]
    fn the_warning_prints_the_text_without_the_comment() {
        let estimate = "- Remaining: done by 2027-01-07 <!-- private note -->";
        let warning = own_date_warning(&record("todo", "2027-01-02"), &body(estimate))
            .expect("a day of its own");
        assert!(
            warning
                .message
                .contains("`- Remaining: done by 2027-01-07`"),
            "{}",
            warning.message
        );
        assert!(
            !warning.message.contains("private note"),
            "{}",
            warning.message
        );
    }

    #[test]
    fn only_a_whole_day_counts() {
        assert!(holds_iso_day("by 2027-01-07"));
        assert!(!holds_iso_day("spec_pin: SPC-001@12027-01-071"));
        assert!(!holds_iso_day("6 agent hours"));
    }
}
