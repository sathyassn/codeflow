//! `codeflow report`: read-only reports over local repository history,
//! refusals and recorded test runs.
//!
//! - `ceremony` (TSK-149): process cost over a window of merged pull requests.
//! - `checks` (TSK-1845): which checks stopped work, how often, and what
//!   recorded test runs cost over a window (default: last 14 days).

use clap::{ArgGroup, Args, Subcommand};
use codeflow_core::ceremony::{self, checks, Window};
use codeflow_core::hooks::policy::Policy;

#[derive(Debug, Args)]
pub struct ReportArgs {
    #[command(subcommand)]
    pub command: ReportCommand,
}

#[derive(Debug, Subcommand)]
pub enum ReportCommand {
    /// Pull requests per logical change, review rounds per pull request
    /// (asked of the host; `unknown` when it cannot answer) and refusals
    /// hit by this clone's hooks and guards, over a window.
    #[command(group(ArgGroup::new("window").args(["prs", "since"]).required(true)))]
    Ceremony {
        /// Pull request numbers, first and last included: `568..644`.
        #[arg(long, value_name = "FIRST..LAST")]
        prs: Option<String>,
        /// Pull requests merged on this UTC date or later (`YYYY-MM-DD`).
        #[arg(long, value_name = "DATE")]
        since: Option<String>,
        /// With `--since`: merged on this UTC date or earlier.
        #[arg(long, value_name = "DATE", requires = "since")]
        until: Option<String>,
    },
    /// Which checks stopped work, how often, and what recorded test runs
    /// cost over a window (default: last 14 days). Read-only; never exits
    /// non-zero because of what it finds.
    Checks {
        /// Stops and test runs on this UTC date or later (`YYYY-MM-DD`).
        /// Default: last 14 days.
        #[arg(long, value_name = "DATE")]
        since: Option<String>,
        /// With `--since`: on this UTC date or earlier (`YYYY-MM-DD`).
        #[arg(long, value_name = "DATE", requires = "since")]
        until: Option<String>,
        /// Print the report as versioned JSON (`checks/v1`).
        #[arg(long)]
        json: bool,
    },
}

#[must_use]
pub fn run(args: &ReportArgs) -> i32 {
    match &args.command {
        ReportCommand::Ceremony { prs, since, until } => {
            run_ceremony(prs.as_deref(), since.as_deref(), until.as_deref())
        }
        ReportCommand::Checks { since, until, json } => {
            run_checks(since.as_deref(), until.as_deref(), *json)
        }
    }
}

fn print_report(block: &codeflow_core::git::TextBlock) {
    print_block!(block);
}

fn run_ceremony(prs: Option<&str>, since: Option<&str>, until: Option<&str>) -> i32 {
    let window = match (prs, since) {
        (Some(prs), _) => Window::numbers(prs),
        (None, Some(since)) => Window::dates(since, until),
        (None, None) => unreachable!("clap requires a window"),
    };
    let window = match window {
        Ok(window) => window,
        Err(error) => {
            eprintln!(
                "codeflow report ceremony: {error}",
                error = crate::cmd::shown(&error)
            );
            return 2;
        }
    };
    let root = match super::repo_root() {
        Ok(root) => root,
        Err(error) => {
            eprintln!("codeflow: {error}", error = crate::cmd::shown(&error));
            return 2;
        }
    };
    let prefixes = match Policy::load(&root) {
        Ok(policy) => policy.git.branch_prefixes,
        Err(error) => {
            eprintln!(
                "codeflow report: cannot read policy: {}",
                codeflow_core::git::display_message(&error)
            );
            return 1;
        }
    };
    match ceremony::build(&root, &prefixes, window, &ceremony::Gh) {
        Ok(report) => {
            print_styled!(report.styled_block(codeflow_core::terminal::stdout_style()));
            0
        }
        Err(error) => {
            eprintln!(
                "codeflow report ceremony: {error}",
                error = crate::cmd::shown(&error)
            );
            1
        }
    }
}

fn run_checks(since: Option<&str>, until: Option<&str>, json: bool) -> i32 {
    let window = match since {
        Some(since) => match checks::ChecksWindow::dates(since, until) {
            Ok(window) => window,
            Err(error) => {
                eprintln!(
                    "codeflow report checks: {error}",
                    error = crate::cmd::shown(&error)
                );
                return 2;
            }
        },
        None => checks::ChecksWindow::last_14_days(),
    };
    let root = match super::repo_root() {
        Ok(root) => root,
        Err(error) => {
            eprintln!("codeflow: {error}", error = crate::cmd::shown(&error));
            return 2;
        }
    };
    let report = checks::build(&root, window);
    if json {
        match serde_json::to_string_pretty(&report) {
            // JSON keeps each value exact: a hidden character in a rule or
            // plane is written as a JSON `\u` escape, never the printer's
            // `\x` form, which is no JSON (`display_json`, TSK-1845).
            Ok(text) => println_block!(codeflow_core::git::TextBlock::json(&text)),
            Err(error) => {
                eprintln!(
                    "codeflow report checks: {error}",
                    error = crate::cmd::shown(&error.to_string())
                );
                return 2;
            }
        }
    } else {
        print_report(&report.block());
    }
    0
}
