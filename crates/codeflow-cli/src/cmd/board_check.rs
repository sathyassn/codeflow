//! `codeflow board check <file>`: the handler the `board` subcommand of the
//! export session calls (`cmd/board.rs`, `BoardCommand::Check`). It reads
//! one `board/v1` file and refuses it when it is not exactly what the
//! export writes.

use std::path::Path;

use codeflow_core::board::check;

/// Exit codes: 0 the document passes, 1 refused, 2 the file cannot be read.
#[must_use]
pub fn run(file: &Path, json: bool) -> i32 {
    let bytes = match std::fs::read(file) {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!(
                "codeflow board check: cannot read {}: {error}",
                crate::cmd::shown(&file.display().to_string())
            );
            return 2;
        }
    };
    let result = check::check(&bytes);
    if json {
        let report = match &result {
            Ok(_) => serde_json::json!({ "passed": true, "refusals": [] }),
            Err(refusals) => serde_json::json!({ "passed": false, "refusals": refusals }),
        };
        println!("{report}");
    } else {
        match &result {
            Ok(board) => println!(
                "{}: board/v1 passes ({} tasks, digest {})",
                crate::cmd::shown(&file.display().to_string()),
                board.tasks.len(),
                board.digest
            ),
            Err(refusals) => {
                for refusal in refusals {
                    println!(
                        "refused at {}: {}",
                        refusal.path,
                        crate::cmd::shown(&refusal.detail)
                    );
                }
            }
        }
    }
    i32::from(result.is_err())
}
