//! `codeflow status [--capabilities] [--delivery] [--closures]` — generated views, never
//! stored.

use clap::Args;
use codeflow_core::status::{collect_status, render_delivery, render_status};

#[derive(Args)]
pub struct StatusArgs {
    /// Show the full capability table (default: counts by status)
    #[arg(long)]
    pub capabilities: bool,

    /// Show the capability-delivery rollup: each capability's epics with their
    /// open/total task counts and next actionable tasks
    #[arg(long)]
    pub delivery: bool,

    /// Show merge evidence and any remaining reasons open tasks cannot close.
    #[arg(long)]
    pub closures: bool,
}

pub fn run(args: &StatusArgs) -> i32 {
    let root = match super::repo_root() {
        Ok(root) => root,
        Err(error) => {
            eprintln!("codeflow: {error}", error = crate::cmd::shown(&error));
            return 2;
        }
    };
    let view = collect_status(&root);
    print_block!(render_status(&view, args.capabilities));
    if args.delivery {
        print_block!(render_delivery(&view));
    }
    if args.closures {
        use codeflow_core::workgraph::closed::{describe, pending_closures, NoClosureEvidence};
        match pending_closures(&root, &NoClosureEvidence) {
            Ok(entries) => {
                for (id, closure) in entries {
                    println!("{id}: {}", super::shown(&describe(&closure)));
                }
            }
            Err(error) => {
                eprintln!("error: {}", super::shown(&error));
                return 1;
            }
        }
    }
    0
}
