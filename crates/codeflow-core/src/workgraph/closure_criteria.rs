//! Report recorded gaps in a task's criteria.

use super::record_text::{outcome_word, AcceptanceBlock, CriteriaList, Criterion, CriterionKey};

/// Criteria a task's closing report must show to readers.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ClosureCriteria {
    /// Marked criteria that were dropped, waived or left unshown.
    pub required_unshown: Vec<String>,
    /// Criteria with a recorded failure. These block closing.
    pub failed: Vec<String>,
    /// Criteria removed from the record or waived in the review.
    pub dropped: Vec<String>,
    /// Criteria the review or record leaves unshown.
    pub unshown: Vec<String>,
}

/// Compare the criteria the reviewer saw with the current criteria. Read
/// explicit gaps from the existing acceptance blocks, even when a review
/// approved the result. The caller must establish the whole gate and review
/// separately.
///
/// # Errors
/// Either criterion list is invalid.
pub fn closure_criteria(
    reviewed: &CriteriaList,
    current: &CriteriaList,
    blocks: &[&AcceptanceBlock],
) -> Result<ClosureCriteria, String> {
    if !reviewed.errors.is_empty() || !current.errors.is_empty() {
        return Err("cannot close a task with invalid acceptance criteria".into());
    }
    let mut findings = ClosureCriteria::default();
    for criterion in &reviewed.items {
        if current.items.iter().any(|entry| entry.id == criterion.id) {
            continue;
        }
        if criterion.is_marked_must() {
            findings.required_unshown.push(criterion.id.clone());
        } else {
            findings.dropped.push(criterion.id.clone());
        }
    }
    for criterion in &current.items {
        let previous = reviewed.items.iter().find(|entry| entry.id == criterion.id);
        let required =
            criterion.is_marked_must() || previous.is_some_and(Criterion::is_marked_must);
        let unchanged =
            previous.is_some_and(|entry| CriterionKey::of(entry) == CriterionKey::of(criterion));
        let mut dropped = false;
        let mut unshown = !unchanged;
        let mut failed = false;
        for block in blocks.iter().filter(|block| !block.superseded) {
            for (_, result) in block.criteria.iter().filter(|(id, _)| id == &criterion.id) {
                match result.outcome.as_str() {
                    "failed" => failed = true,
                    "waived" | "dropped" => dropped = true,
                    "verified" => {}
                    _ => unshown = true,
                }
            }
            if criterion.is_journey() {
                failed |= outcome_word(&block.journey) == "failed";
                unshown |= outcome_word(&block.journey) == "not shown";
            }
            let not_verified = block.not_verified.trim();
            if !not_verified.starts_with("none:") {
                unshown |= not_verified
                    .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
                    .any(|word| word == criterion.id);
            }
        }
        if failed {
            findings.failed.push(criterion.id.clone());
        } else if required && (dropped || unshown) {
            findings.required_unshown.push(criterion.id.clone());
        } else if dropped {
            findings.dropped.push(criterion.id.clone());
        } else if unshown {
            findings.unshown.push(criterion.id.clone());
        }
    }
    Ok(findings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workgraph::record_text::{parse_acceptance, parse_criteria};

    #[test]
    fn a_required_criterion_stays_open_when_the_record_names_a_gap() {
        let criteria = parse_criteria(
            "## Acceptance Criteria\n\n- AC-1 (must) Refuse an invalid update.\n- AC-2 An old option is available.\n- AC-3 The output describes the update.\n- AC-4 The command shows the version.\n",
        );
        assert!(criteria.errors.is_empty());
        let mut current = criteria.clone();
        current.items.retain(|criterion| criterion.id != "AC-2");
        let mut review = parse_acceptance(
            "acceptance:\n  reviewed: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n  review: https://example.test/review\n  criteria:\n    AC-3: waived | outside scope\n  journey: not applicable\n  not_verified: AC-4 needs a live check\n  follow_ups: none\n  verdict: approved\n",
        )
        .unwrap();

        assert_eq!(
            closure_criteria(&criteria, &current, &[&review]).unwrap(),
            ClosureCriteria {
                dropped: vec!["AC-2".into(), "AC-3".into()],
                unshown: vec!["AC-4".into()],
                ..ClosureCriteria::default()
            }
        );
        assert_eq!(
            closure_criteria(&criteria, &criteria, &[]).unwrap(),
            ClosureCriteria::default()
        );
        review.not_verified = "The live check for AC-1 and AC-4 did not run".into();
        let unshown = closure_criteria(&criteria, &current, &[&review]).unwrap();
        assert_eq!(unshown.required_unshown, ["AC-1"]);
        review.not_verified = "none".into();
        review.criteria[0].0 = "AC-1".into();
        let waived = closure_criteria(&criteria, &current, &[&review]).unwrap();
        assert_eq!(waived.required_unshown, ["AC-1"]);
        review.criteria[0].1.outcome = "failed".into();
        let failed = closure_criteria(&criteria, &current, &[&review]).unwrap();
        assert_eq!(failed.failed, ["AC-1"]);

        current.items.retain(|criterion| criterion.id != "AC-1");
        let removed = closure_criteria(&criteria, &current, &[]).unwrap();
        assert_eq!(removed.required_unshown, ["AC-1"]);
    }
}
