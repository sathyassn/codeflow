//! Validate review evidence without consulting a repository or a provider.

use serde::Serialize;
use serde_json::Value;

use crate::strict_json::parse_strict_json;

/// What a head or base SHA must be, in a receipt and as an expected value.
pub const FULL_SHA: &str = "expected 40 hexadecimal digits";

/// The revision the caller expects the review to cover.
#[derive(Clone, Copy)]
pub struct Expected<'a> {
    /// Full SHA of the reviewed head.
    pub head: &'a str,
    /// Full SHA of the comparison base.
    pub base: &'a str,
}

/// A field error in a review receipt. The root field is `$`.
#[derive(Debug, Serialize)]
pub struct Finding {
    /// Dotted path within the receipt.
    pub field: String,
    /// Expected value or input error.
    pub message: String,
}

fn finding(field: &str, message: &str) -> Finding {
    Finding {
        field: field.to_owned(),
        message: message.to_owned(),
    }
}

/// What a receipt says, whether or not it is valid. A field the receipt lacks
/// or fills with another type is `null`.
#[derive(Debug, Default, Serialize)]
pub struct Recorded {
    /// The verdict, when it is `APPROVE` or `CHANGES`.
    pub verdict: Option<String>,
    /// What the review covered.
    pub scope: Scope,
}

/// The revision a review covered and what it left unchecked, as recorded.
#[derive(Debug, Default, Serialize)]
pub struct Scope {
    /// The reviewed head.
    pub head_sha: Option<String>,
    /// The comparison base.
    pub base_sha: Option<String>,
    /// What the review left unchecked.
    pub not_verified: Option<String>,
}

/// Read what the receipt in `bytes` says. A receipt that cannot be read, or
/// that repeats a field, says nothing.
#[must_use]
pub fn recorded(bytes: &[u8]) -> Recorded {
    let Ok(receipt) = parse_strict_json::<Value>(bytes) else {
        return Recorded::default();
    };
    let text = |field: &str| {
        receipt
            .get(field)
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    Recorded {
        verdict: text("verdict").filter(|v| matches!(v.as_str(), "APPROVE" | "CHANGES")),
        scope: Scope {
            head_sha: text("head_sha"),
            base_sha: text("base_sha"),
            not_verified: text("not_verified"),
        },
    }
}

/// Whether `value` is a full SHA in either letter case.
#[must_use]
pub fn is_full_sha(value: &str) -> bool {
    value.len() == 40 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Check required fields, consistency between the verdict and counts, and
/// that the receipt names the `expected` revision. Without one the result
/// always holds a finding that the revision was not compared.
#[must_use]
pub fn check(bytes: &[u8], expected: Option<Expected<'_>>) -> Vec<Finding> {
    let receipt = match parse_strict_json::<Value>(bytes) {
        Ok(value) if value.is_object() => value,
        Ok(_) => return vec![finding("$", "expected a JSON object")],
        Err(error) => {
            let (line, column) = (error.line(), error.column());
            // JSON that reads but is refused repeats a field, so it could
            // name two heads or two verdicts.
            let what = if error.is_data() {
                "repeated field"
            } else {
                "invalid JSON"
            };
            let message = format!("{what} at line {line}, column {column}");
            return vec![finding("$", &message)];
        }
    };
    let mut findings = Vec::new();
    for (field, expected) in [
        ("head_sha", expected.map(|e| e.head)),
        ("base_sha", expected.map(|e| e.base)),
    ] {
        match (receipt[field].as_str().filter(|s| is_full_sha(s)), expected) {
            (None, _) => findings.push(finding(field, FULL_SHA)),
            (Some(named), Some(expected)) if !named.eq_ignore_ascii_case(expected) => {
                let message = format!("{named} is another revision; expected {expected}");
                findings.push(finding(field, &message));
            }
            _ => {}
        }
    }
    let verdict = receipt["verdict"].as_str();
    if !matches!(verdict, Some("APPROVE" | "CHANGES")) {
        findings.push(finding("verdict", "expected APPROVE or CHANGES"));
    }
    if verdict == Some("APPROVE")
        && ["blocking", "high"].iter().any(|&level| {
            receipt["severity_counts"][level]
                .as_u64()
                .is_some_and(|n| n > 0)
        })
    {
        findings.push(finding(
            "verdict",
            "APPROVE requires zero blocking and high findings",
        ));
    }
    for level in ["blocking", "high", "medium", "low"] {
        if !receipt["severity_counts"][level].is_u64() {
            findings.push(finding(
                &format!("severity_counts.{level}"),
                "expected a nonnegative integer",
            ));
        }
    }
    for field in ["reviewer_independence", "not_verified"] {
        if receipt[field].as_str().is_none_or(|s| s.trim().is_empty()) {
            findings.push(finding(field, "expected a nonblank string"));
        }
    }
    if expected.is_none() {
        findings.push(finding(
            "$",
            "revision not compared; pass the expected --head and --base",
        ));
    }
    findings
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn receipt() -> Value {
        json!({
            "head_sha": "a".repeat(40),
            "base_sha": "F".repeat(40),
            "verdict": "APPROVE",
            "severity_counts": {"blocking": 0, "high": 0, "medium": 0, "low": 2},
            "reviewer_independence": "Reviewer and author used different model families.",
            "not_verified": "Hosted checks",
        })
    }

    /// Check `value` against the revision [`receipt`] names.
    fn check_expected(value: &Value) -> Vec<Finding> {
        let (head, base) = ("a".repeat(40), "f".repeat(40));
        let expected = Expected {
            head: &head,
            base: &base,
        };
        check(value.to_string().as_bytes(), Some(expected))
    }

    #[test]
    fn both_verdicts_are_valid() {
        let mut value = receipt();
        assert!(check_expected(&value).is_empty());
        value["verdict"] = json!("CHANGES");
        value["severity_counts"]["blocking"] = json!(1);
        assert!(check_expected(&value).is_empty());
    }

    #[test]
    fn approval_requires_zero_blocking_and_high_counts() {
        for level in ["blocking", "high"] {
            let mut value = receipt();
            value["severity_counts"][level] = json!(1);
            let findings = check_expected(&value);
            assert_eq!(findings.len(), 1, "{level}");
            assert_eq!(findings[0].field, "verdict");
        }
    }

    #[test]
    fn each_required_field_is_checked_independently() {
        for (pointer, invalid) in [
            ("/head_sha", json!("z".repeat(40))),
            ("/base_sha", json!("a".repeat(39))),
            ("/verdict", json!("approve")),
            ("/severity_counts/blocking", json!(-1)),
            ("/severity_counts/high", json!(0.5)),
            ("/severity_counts/medium", json!("1")),
            ("/severity_counts/low", json!(true)),
            ("/reviewer_independence", json!(" \u{2003} ")),
            ("/not_verified", json!([])),
        ] {
            let mut value = receipt();
            *value.pointer_mut(pointer).unwrap() = invalid;
            let findings = check_expected(&value);
            assert_eq!(findings.len(), 1, "{pointer}");
            assert_eq!(findings[0].field, pointer[1..].replace('/', "."));
        }
        assert_eq!(check_expected(&json!({})).len(), 9);
    }
}
