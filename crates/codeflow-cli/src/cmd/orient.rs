//! `codeflow orient` — print the session-start digest and line drift directly
//! (charter §3.1/§3.4). It prints the terminal form,
//! [`orient::generate_for_terminal`], with the cf-ui signs and state words
//! (TSK-1844); the `session-orient` hook injects [`orient::generate`], which
//! stays byte for byte as it was, so the two texts differ.

use codeflow_core::hooks::orient;
use codeflow_core::terminal::stdout_style;

/// Print the digest; returns the process exit code.
#[must_use]
pub fn run() -> i32 {
    let cwd = std::env::current_dir().unwrap_or_else(|_| ".".into());
    let root = match super::project_root(&cwd) {
        Ok(root) => root,
        Err(error) => {
            eprintln!(
                "codeflow: cannot read project root: {error}",
                error = crate::cmd::shown(&error)
            );
            return 2;
        }
    };
    print_styled!(orient::generate_for_terminal(&root, stdout_style()));
    0
}
