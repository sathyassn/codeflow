//! Offline receipt checks. A valid receipt can still request changes.

use std::path::PathBuf;

use codeflow_core::review_receipt::{self, Expected, Finding, Recorded};
use serde_json::json;

#[derive(clap::Subcommand)]
pub enum ReviewCommand {
    /// Check a JSON verdict receipt against the expected revision and report findings in shadow mode by default.
    ReceiptCheck {
        path: PathBuf,
        /// Full SHA the reviewed head must be. Without it the revision is not compared and the receipt is not valid.
        #[arg(long, value_name = "SHA", value_parser = full_sha, requires = "base")]
        head: Option<String>,
        /// Full SHA the comparison base must be. Goes with --head.
        #[arg(long, value_name = "SHA", value_parser = full_sha, requires = "head")]
        base: Option<String>,
        /// Exit 1 on receipt validation errors, a different revision or no expected revision.
        #[arg(long)]
        strict: bool,
    },
}

fn full_sha(value: &str) -> Result<String, &'static str> {
    if review_receipt::is_full_sha(value) {
        Ok(value.to_owned())
    } else {
        Err(review_receipt::FULL_SHA)
    }
}

pub fn run(command: &ReviewCommand) -> i32 {
    let ReviewCommand::ReceiptCheck {
        path,
        head,
        base,
        strict,
    } = command;
    let expected = head
        .as_deref()
        .zip(base.as_deref())
        .map(|(head, base)| Expected { head, base });
    let (recorded, findings) = match std::fs::read(path) {
        Ok(bytes) => (
            review_receipt::recorded(&bytes),
            review_receipt::check(&bytes, expected),
        ),
        Err(error) => (
            Recorded::default(),
            vec![Finding {
                field: "$".into(),
                message: format!("cannot read receipt ({})", error.kind()),
            }],
        ),
    };
    let valid = findings.is_empty();
    let report = json!({
        "mode": if *strict { "strict" } else { "shadow" },
        "valid": valid,
        "verdict": recorded.verdict,
        "scope": recorded.scope,
        "findings": findings,
    });
    println!("{report}");
    i32::from(*strict && !valid)
}
