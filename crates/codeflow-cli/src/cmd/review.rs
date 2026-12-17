//! Offline receipt checks. A valid receipt can still request changes.

use std::path::PathBuf;

use codeflow_core::review_receipt::{self, Finding};
use serde_json::json;

#[derive(clap::Subcommand)]
pub enum ReviewCommand {
    /// Check a JSON verdict receipt and report findings in shadow mode by default.
    ReceiptCheck {
        path: PathBuf,
        /// Exit 1 if the receipt has any findings.
        #[arg(long)]
        strict: bool,
    },
}

pub fn run(command: &ReviewCommand) -> i32 {
    let ReviewCommand::ReceiptCheck { path, strict } = command;
    let findings = match std::fs::read(path) {
        Ok(bytes) => review_receipt::check(&bytes),
        Err(error) => vec![Finding {
            field: "$".into(),
            message: format!("cannot read receipt ({})", error.kind()),
        }],
    };
    let valid = findings.is_empty();
    let report = json!({
        "mode": if *strict { "strict" } else { "shadow" },
        "valid": valid,
        "findings": findings,
    });
    println!("{report}");
    i32::from(*strict && !valid)
}
