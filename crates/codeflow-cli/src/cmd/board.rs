//! `codeflow board`: the `board/v1` export of this repository and its
//! check (TSK-1741, ADR-NNNN, `docs/architecture/work-boards.md`).
//!
//! `export` is written by the export session; `check` by the goal-record
//! session, whose handler is `cmd::board_check::run`.

use std::path::PathBuf;

use clap::{Args, Subcommand};
use codeflow_core::board::{doc, export};

#[derive(Debug, Args)]
pub struct BoardArgs {
    #[command(subcommand)]
    pub command: BoardCommand,
}

#[derive(Debug, Subcommand)]
pub enum BoardCommand {
    /// Write the board/v1 document of this repository: goal, epics and tasks, with every state calculated from Git, test runs and review records.
    Export {
        /// Read nothing from the host: no network and no `gh`. The same repository gives the same bytes.
        #[arg(long)]
        offline: bool,
        /// The time staleness is judged against, UTC as YYYY-MM-DDTHH:MM:SSZ. Default offline: the committer time of the commit read.
        #[arg(long, value_name = "TIME")]
        as_of: Option<String>,
        /// Describe this commit of main instead of the checkout: records, main and the stamp are read at it. Refused unless it is on the first-parent history of main.
        #[arg(long, value_name = "COMMIT")]
        at: Option<String>,
        /// Write to this file instead of standard output.
        #[arg(long, short = 'o', value_name = "FILE")]
        output: Option<PathBuf>,
    },
    /// Check a board/v1 document: strict JSON, unknown fields, facts, order, counts and digest. Exits 1 when refused, naming each refusal.
    Check {
        /// The document to check.
        #[arg(value_name = "FILE")]
        file: PathBuf,
        /// Print the result as JSON.
        #[arg(long)]
        json: bool,
    },
}

#[must_use]
pub fn run(args: &BoardArgs) -> i32 {
    match &args.command {
        BoardCommand::Export {
            offline,
            as_of,
            at,
            output,
        } => run_export(*offline, as_of.clone(), at.clone(), output.as_ref()),
        BoardCommand::Check { file, json } => super::board_check::run(file, *json),
    }
}

/// The export options with this binary's stamp. `codeflow goal show` calls
/// this too, so both commands stamp the document the same way.
#[must_use]
pub fn options(offline: bool, as_of: Option<String>) -> export::Options {
    export::Options {
        offline,
        as_of,
        codeflow_version: env!("CARGO_PKG_VERSION").to_string(),
        codeflow_source: env!("CODEFLOW_SOURCE_REVISION").to_string(),
        home: codeflow_core::registry::codeflow_home(),
        at: None,
    }
}

fn run_export(
    offline: bool,
    as_of: Option<String>,
    at: Option<String>,
    output: Option<&PathBuf>,
) -> i32 {
    let root = match super::repo_root() {
        Ok(root) => root,
        Err(error) => {
            eprintln!("codeflow: {error}", error = crate::cmd::shown(&error));
            return 2;
        }
    };
    let options = export::Options {
        at,
        ..options(offline, as_of)
    };
    let board = match export::collect(&root, &options) {
        Ok(board) => board,
        Err(error) => {
            eprintln!(
                "codeflow board export: {error}",
                error = crate::cmd::shown(&error)
            );
            return 1;
        }
    };
    let bytes = match doc::to_file_bytes(&board) {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!("codeflow board export: cannot write the document: {error}");
            return 1;
        }
    };
    // `-o` writes a new file beside the target and renames it over the
    // target only when it is whole; a link at the target is replaced, never
    // written through. When the write stops, the old board stays.
    let written = if let Some(path) = output {
        codeflow_core::file_lock::atomic_write(path, &bytes)
            .map_err(|error| format!("cannot write {}: {error}", path.display()))
    } else {
        use std::io::Write as _;
        std::io::stdout()
            .write_all(&bytes)
            .map_err(|error| format!("cannot write to standard output: {error}"))
    };
    if let Err(error) = written {
        eprintln!("codeflow board export: {error}");
        return 1;
    }
    0
}
