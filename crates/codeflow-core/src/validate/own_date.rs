//! Work runs by order and need, never by a day of its own (TSK-1837).
//!
//! A new open task or epic gives its `## Estimate` as agent hours left and
//! the order of its tasks. A day stands there only where somebody outside
//! sets it, named under `- Outside dates:`. A record created before the rule
//! is history and never warns, so no older record changes its result.

use std::collections::HashMap;

use super::{get_string_field, ValidationWarning};

/// The day the rule took effect. Only a record whose `created` is on or
/// after it is judged; a missing or unreadable `created` is history.
pub(crate) const ORDER_RULE_SINCE: &str = "2026-12-27";

/// The section the rule reads, written at the start of a line.
const ESTIMATE_HEADING: &str = "## Estimate";

/// Lines of the section that may carry a day: the outside dates, and the
/// in-work notes that record what happened rather than plan.
const DATED_LINES_ALLOWED: &[&str] = &["- Outside dates:", "- Half-top:", "- Cause:"];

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
            "the `## Estimate` plans by a day of its own (`{line}`); give the order and agent hours left, and a day only under `- Outside dates:` with who or what sets it"
        ),
        clearing: &crate::remedy::RECORD_OWN_DATE,
    })
}

/// Whether `created` is a `YYYY-MM-DD` day on or after the rule.
fn created_since_rule(created: &str) -> bool {
    let day = created.trim().get(..10).unwrap_or_default();
    is_iso_day(day) && day >= ORDER_RULE_SINCE
}

/// The first line of the `## Estimate` section that plans by a day of its
/// own: a milestone scenario, or a `YYYY-MM-DD` day outside the allowed
/// lines.
fn planned_day(body: &str) -> Option<&str> {
    let mut inside = false;
    for line in body.lines() {
        if line.starts_with("## ") || line.starts_with("# ") {
            inside = line.trim_end() == ESTIMATE_HEADING;
            continue;
        }
        let text = line.trim();
        if !inside
            || DATED_LINES_ALLOWED
                .iter()
                .any(|start| text.starts_with(start))
        {
            continue;
        }
        if text.starts_with("- Milestone scenario") || holds_iso_day(text) {
            return Some(text);
        }
    }
    None
}

fn holds_iso_day(text: &str) -> bool {
    let bytes = text.as_bytes();
    (0..bytes.len().saturating_sub(9)).any(|at| {
        text.get(at..at + 10).is_some_and(is_iso_day)
            && !bytes.get(at + 10).is_some_and(u8::is_ascii_digit)
            && (at == 0 || !bytes[at - 1].is_ascii_digit())
    })
}

fn is_iso_day(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 10
        && bytes.iter().enumerate().all(|(at, byte)| match at {
            4 | 7 => *byte == b'-',
            _ => byte.is_ascii_digit(),
        })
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
    fn a_day_elsewhere_in_the_record_is_not_the_estimate() {
        let text = "## Description\n\nRuled on 2027-01-02.\n\n## Estimate\n- Remaining: 4 agent hours\n\n## Closeout\n\n- 2027-01-03 landed\n";
        assert!(own_date_warning(&record("todo", "2027-01-02"), text).is_none());
    }

    #[test]
    fn only_a_whole_day_counts() {
        assert!(holds_iso_day("by 2027-01-07"));
        assert!(!holds_iso_day("spec_pin: SPC-001@12027-01-071"));
        assert!(!holds_iso_day("6 agent hours"));
    }
}
