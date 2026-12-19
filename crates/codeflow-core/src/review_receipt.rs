//! Validate review evidence without consulting a repository or a provider.

use serde::Serialize;
use serde_json::Value;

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

/// Check required fields and consistency between the verdict and counts.
#[must_use]
pub fn check(bytes: &[u8]) -> Vec<Finding> {
    let receipt = match serde_json::from_slice::<Value>(bytes) {
        Ok(value) if value.is_object() => value,
        Ok(_) => return vec![finding("$", "expected a JSON object")],
        Err(error) => {
            let (line, column) = (error.line(), error.column());
            let message = format!("invalid JSON at line {line}, column {column}");
            return vec![finding("$", &message)];
        }
    };
    let mut findings = Vec::new();
    for field in ["head_sha", "base_sha"] {
        if !receipt[field]
            .as_str()
            .is_some_and(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            findings.push(finding(field, "expected 40 hexadecimal digits"));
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

    #[test]
    fn both_verdicts_are_valid() {
        let mut value = receipt();
        assert!(check(value.to_string().as_bytes()).is_empty());
        value["verdict"] = json!("CHANGES");
        value["severity_counts"]["blocking"] = json!(1);
        assert!(check(value.to_string().as_bytes()).is_empty());
    }

    #[test]
    fn approval_requires_zero_blocking_and_high_counts() {
        for level in ["blocking", "high"] {
            let mut value = receipt();
            value["severity_counts"][level] = json!(1);
            let findings = check(value.to_string().as_bytes());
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
            let findings = check(value.to_string().as_bytes());
            assert_eq!(findings.len(), 1, "{pointer}");
            assert_eq!(findings[0].field, pointer[1..].replace('/', "."));
        }
        assert_eq!(check(b"{}").len(), 9);
    }
}
