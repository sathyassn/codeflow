//! `codeflow goal show` and `codeflow goal check`: the goal record of this
//! repository (`project-management/goal.md`). Both read only; neither
//! writes a file or starts a network or host process.

use clap::{Args, Subcommand};
use codeflow_core::board::{export, goal};

#[derive(Debug, Args)]
pub struct GoalArgs {
    #[command(subcommand)]
    pub command: GoalCommand,
}

#[derive(Debug, Subcommand)]
pub enum GoalCommand {
    /// Show the goal approved on main, the calculated state of each
    /// condition and delivery, the next delivery and what it still needs.
    Show {
        /// Print the view as JSON, from the same data as the text.
        #[arg(long)]
        json: bool,
    },
    /// Refuse a broken goal record. Off main, also compare it with the
    /// version on main and print the change in one line.
    Check {
        /// The ref holding the approved version (default: origin/main, else main).
        #[arg(long, value_name = "REF")]
        base: Option<String>,
        /// Print the report as JSON.
        #[arg(long)]
        json: bool,
    },
}

/// Exit codes: 0 passed or shown, 1 refused, 2 could not run.
#[must_use]
pub fn run(args: &GoalArgs) -> i32 {
    let root = match super::repo_root() {
        Ok(root) => root,
        Err(error) => {
            eprintln!("codeflow goal: {}", crate::cmd::shown(&error));
            return 2;
        }
    };
    match &args.command {
        GoalCommand::Show { json } => {
            // The same options `codeflow board export --offline` uses,
            // built by the export session's CLI (`cmd/board.rs`).
            let options = super::board::options(true, None);
            let board = match export::collect(&root, &options) {
                Ok(board) => board,
                Err(error) => {
                    eprintln!("codeflow goal show: {}", crate::cmd::shown(&error));
                    return 2;
                }
            };
            if *json {
                match serde_json::to_string_pretty(&board.goal) {
                    Ok(text) => println!("{text}"),
                    Err(error) => {
                        eprintln!(
                            "codeflow goal show: {}",
                            crate::cmd::shown(&error.to_string())
                        );
                        return 2;
                    }
                }
            } else {
                let scope_state = |id: &str| {
                    board
                        .tasks
                        .iter()
                        .find(|task| task.id == id)
                        .and_then(|task| task.state.clone())
                };
                print!(
                    "{}",
                    crate::cmd::shown(&goal::render(&board.goal, &scope_state))
                );
            }
            0
        }
        GoalCommand::Check { base, json } => {
            let report = match goal::check(&root, base.as_deref()) {
                Ok(report) => report,
                Err(error) => {
                    eprintln!("codeflow goal check: {}", crate::cmd::shown(&error));
                    return 2;
                }
            };
            if *json {
                match serde_json::to_string_pretty(&report) {
                    Ok(text) => println!("{text}"),
                    Err(error) => {
                        eprintln!(
                            "codeflow goal check: {}",
                            crate::cmd::shown(&error.to_string())
                        );
                        return 2;
                    }
                }
            } else {
                if let Some(change) = &report.change {
                    println!("{}", crate::cmd::shown(change));
                }
                for problem in &report.problems {
                    println!(
                        "refused ({}): {}",
                        serde_key(problem.key),
                        crate::cmd::shown(&problem.to_string())
                    );
                }
                for damaged in &report.damaged_records {
                    println!("damaged record: {}", crate::cmd::shown(damaged));
                }
                if report.passed() {
                    println!("{}: the goal record passes", report.path);
                }
            }
            i32::from(!report.passed())
        }
    }
}

/// The key as it appears in JSON, such as `first_date_changed`.
fn serde_key(key: codeflow_core::board::model::GoalErrorKey) -> String {
    serde_json::to_value(key)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_default()
}
