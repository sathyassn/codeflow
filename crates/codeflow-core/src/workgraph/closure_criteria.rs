//! Determine which criteria a review and its passing tests show.

use super::record_text::{AcceptanceBlock, CriteriaList, CriterionKey};

/// Criteria a task's closing report must show to readers.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ClosureCriteria {
    /// Explicitly marked requirements without proof. These block closing.
    pub required_without_test: Vec<String>,
    /// Criteria removed from the record or waived in the review.
    pub dropped: Vec<String>,
    /// Criteria still in the record which have no passing test evidence.
    pub unshown: Vec<String>,
}

/// Compare the criteria the reviewer saw with the current criteria. The
/// acceptance block must come from that review, and `passed` must look up
/// its existing evidence references in tests of the landed tree.
///
/// # Errors
/// Either criterion list is invalid.
pub fn closure_criteria(
    reviewed: &CriteriaList,
    current: &CriteriaList,
    acceptance: Option<&AcceptanceBlock>,
    passed: impl Fn(&str) -> bool,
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
            findings.required_without_test.push(criterion.id.clone());
        } else {
            findings.dropped.push(criterion.id.clone());
        }
    }
    for criterion in &current.items {
        let previous = reviewed.items.iter().find(|entry| entry.id == criterion.id);
        let required =
            criterion.is_marked_must() || previous.is_some_and(|entry| entry.is_marked_must());
        let result = acceptance
            .filter(|block| !block.superseded && block.verdict == "approved")
            .and_then(|block| {
                let mut results = block.criteria.iter().filter(|(id, _)| id == &criterion.id);
                let (_, result) = results.next()?;
                results.next().is_none().then_some(result)
            });
        let unchanged =
            previous.is_some_and(|entry| CriterionKey::of(entry) == CriterionKey::of(criterion));
        if unchanged
            && result
                .is_some_and(|result| result.outcome == "verified" && passed(result.evidence.trim()))
        {
            continue;
        }
        if required {
            findings.required_without_test.push(criterion.id.clone());
        } else if unchanged && result.is_some_and(|result| result.outcome == "waived") {
            findings.dropped.push(criterion.id.clone());
        } else {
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
    fn a_required_criterion_needs_its_test_and_the_reader_sees_other_gaps() {
        let criteria = parse_criteria(
            "## Acceptance Criteria\n\n- AC-1 (must) Refuse an invalid update.\n- AC-2 An old option is available.\n- AC-3 The output describes the update.\n- AC-4 The command shows the version.\n",
        );
        assert!(criteria.errors.is_empty());
        let mut current = criteria.clone();
        current.items.retain(|criterion| criterion.id != "AC-2");
        let review = parse_acceptance(
            "acceptance:\n  reviewed: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n  review: https://example.test/review\n  criteria:\n    AC-1: verified | refuses_invalid_update\n    AC-3: waived | outside scope\n    AC-4: verified | shows_version\n  journey: not applicable\n  not_verified: none\n  follow_ups: none\n  verdict: approved\n",
        )
        .unwrap();

        let proved = |test: &str| test == "refuses_invalid_update";
        assert_eq!(
            closure_criteria(&criteria, &current, Some(&review), proved).unwrap(),
            ClosureCriteria {
                required_without_test: vec![],
                dropped: vec!["AC-2".into(), "AC-3".into()],
                unshown: vec!["AC-4".into()],
            }
        );
        let missing = closure_criteria(&criteria, &current, Some(&review), |_| false).unwrap();
        assert_eq!(missing.required_without_test, ["AC-1"]);
        let mut waived = review;
        waived.criteria[0].1.outcome = "waived".into();
        let result = closure_criteria(&criteria, &current, Some(&waived), |_| true).unwrap();
        assert_eq!(result.required_without_test, ["AC-1"]);

        current.items.retain(|criterion| criterion.id != "AC-1");
        let removed = closure_criteria(&criteria, &current, None, |_| false).unwrap();
        assert_eq!(removed.required_without_test, ["AC-1"]);
    }
}
