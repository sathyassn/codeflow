//! `codeflow test` — the generic test gate (charter §3.1, AC #7).

mod surface;

use clap::{ArgGroup, Args, Subcommand};
use codeflow_core::registry::codeflow_home;
use codeflow_core::testing::gate::{
    gate_uses_cargo, run_gate_with_options, runnable_targets, CoverageReport, FailureReport,
    GateOptions, GateOutcome,
};
use codeflow_core::testing::gate_grant::check_gate_grant;
use codeflow_core::testing::gate_guard::{
    acquire_gate_lock, check_cargo_target_dir, gate_lock_status, lock_dirs, GateLock,
};
use codeflow_core::testing::setup::prompt::TerminalPromptProvider;
use codeflow_core::testing::setup::{self, SetupError, SetupResult};

#[derive(Args)]
#[allow(clippy::struct_excessive_bools)] // one bool per command-line flag
pub struct TestArgs {
    /// Optional subcommand. When omitted, `codeflow test` runs the gate.
    #[command(subcommand)]
    pub command: Option<TestCommand>,

    /// Full (default) and essential take a heavy-run slot for the run; quick takes
    /// one when its first heavy target starts. Heavy runs in any worktree or project
    /// run at once; past the host's job budget a run uses fewer jobs.
    /// Undeclared quick targets use `execution.quick_default_class` (light by default).
    /// Only a `host_exclusive` target runs alone; while one holds the host, heavy
    /// work waits up to `--wait-seconds` (default zero), then refuses. Under `codeflow reserve` quick uses its slot (Unix).
    /// With no quick targets, quick uses essential targets, heavy unless declared light.
    #[arg(long, default_value = "full", value_parser = ["full", "quick", "essential"])]
    pub mode: String,

    /// Seconds heavy work waits for a host-exclusive target, or a
    /// host-exclusive target for other heavy runs. Default zero.
    #[arg(long, value_name = "SECONDS")]
    pub wait_seconds: Option<u64>,

    /// Read recorded lock holders and their start times without running targets.
    /// Records are snapshots; admission still checks the OS lock and live target groups.
    #[arg(long, conflicts_with_all = ["mode", "strict", "since", "all", "only", "config", "wait_seconds"])]
    pub lock_status: bool,

    /// Name the targets a run in this mode would execute here, without running any.
    /// Exits 0 when there is at least one, 3 when there is none, and 1 when the
    /// repository or its test config cannot be used.
    #[arg(long, conflicts_with_all = ["lock_status", "strict", "since", "all", "only", "config", "wait_seconds"])]
    pub would_run: bool,

    /// Exit non-zero when no targets executed or a requested target was skipped.
    /// Explicit --only and mode exclusions are not skips.
    /// Use for scripted callers that require execution evidence.
    #[arg(long)]
    pub strict: bool,

    /// Accepted and narrows nothing: no local run record earns selection
    /// credit (ADR-0089), so every eligible target runs.
    #[arg(long, conflicts_with = "all")]
    pub since: Option<String>,

    /// Run every target, including the binary determinism check at epic close.
    /// With `--only`, the named targets keep that full-strength check.
    #[arg(long)]
    pub all: bool,

    /// Run only these targets and their prerequisites, comma separated or
    /// repeated, to split one gate across parallel CI jobs. A limited run
    /// is never recorded as complete evidence, and an unknown name is
    /// refused before any target starts.
    #[arg(
        long,
        value_name = "TARGET",
        value_delimiter = ',',
        conflicts_with = "since"
    )]
    pub only: Vec<String>,

    /// Read the targets from this test config file instead of
    /// `.codeflow/test-config.json`, with no fallback to it or to stack
    /// detection; targets still run in this repository. A missing path, a
    /// symbolic link or a file that is not regular or readable is refused
    /// before any target starts.
    #[arg(long, value_name = "PATH")]
    pub config: Option<std::path::PathBuf>,
}

#[derive(Subcommand)]
pub enum TestCommand {
    /// Configure `.codeflow/test-config.json` using root detection, an embedded
    /// template, or an appended target. Safe auto-detection is the default.
    Setup(SetupArgs),
    /// Report missing test classes for changed paths as JSON without running the gate.
    Surface {
        /// Exit 1 for missing classes. Shadow mode reports gaps and exits 0.
        #[arg(long)]
        strict: bool,
    },
}

#[derive(Args)]
#[command(group(
    ArgGroup::new("setup-action")
        .args(["list_templates", "template", "add_target"])
        .multiple(false)
))]
pub struct SetupArgs {
    /// List the test-config templates embedded in this binary.
    #[arg(long)]
    pub list_templates: bool,

    /// Write an embedded test-config template by name.
    #[arg(long, value_name = "NAME")]
    pub template: Option<String>,

    /// Explicitly replace an existing config when applying --template.
    #[arg(long, requires = "template")]
    pub replace: bool,

    /// Interactively append one target to the existing config.
    #[arg(long)]
    pub add_target: bool,
}

/// A gate flag that `codeflow test setup` cannot honour.
fn setup_conflict(args: &TestArgs) -> Option<&'static str> {
    if args.lock_status {
        Some("--lock-status")
    } else if args.would_run {
        Some("--would-run")
    } else if args.config.is_some() {
        Some("--config (setup writes .codeflow/test-config.json)")
    } else {
        None
    }
}

fn print_target(
    r: &codeflow_core::testing::gate::GateTargetResult,
    style: codeflow_core::terminal::Style,
) {
    use codeflow_core::terminal::{Line, Sign};
    let left = r
        .supervision
        .as_ref()
        .map_or(&[][..], |info| info.cleanup_not_complete.as_slice());
    let (token, suffix) = if r.passed() && !left.is_empty() {
        (
            Sign::NeedsYou.with_word("Passed", style),
            ", clean-up not complete".to_string(),
        )
    } else if r.passed() {
        (Sign::Approved.with_word("Passed", style), String::new())
    } else {
        let detail = r
            .supervision
            .as_ref()
            .filter(|info| info.status == r.status)
            .map(codeflow_core::testing::runner::deadline::Supervision::detail)
            .filter(|detail| detail != r.status.label())
            .map(|detail| format!(": {detail}"))
            .unwrap_or_default();
        (r.status.token(style), detail)
    };
    // A target name is checkout text, shown as one line after a
    // fixed label (TSK-388).
    let mut line = Line::new();
    line.text(&format!(
        "target {}: ",
        codeflow_core::git::display_text(&r.name)
    ));
    line.token(&token);
    line.text(&format!(
        "{suffix} (exit {}, {} ms)",
        r.exit_code, r.duration_ms
    ));
    println_line!(line);
    for detail in left {
        println!(
            "  clean-up not complete: {}",
            codeflow_core::git::display_text(detail)
        );
    }
    if let Some(reason) = r
        .supervision
        .as_ref()
        .and_then(|s| s.early_stall_unavailable.as_ref())
    {
        println!(
            "  early stall unavailable: {}",
            codeflow_core::git::display_text(reason)
        );
    }
    if !r.passed() {
        print_failure(r);
    }
}

pub fn run(args: &TestArgs) -> i32 {
    if let Some(TestCommand::Setup(setup_args)) = &args.command {
        if let Some(flag) = setup_conflict(args) {
            eprintln!("codeflow test: {flag} cannot be combined with setup");
            return 2;
        }
        return run_setup(setup_args);
    }

    let root = match super::repo_root() {
        Ok(root) => root,
        Err(error) => {
            eprintln!("codeflow: {error}", error = crate::cmd::shown(&error));
            // For `--would-run`, 2 is left to a codeflow without the option.
            return if args.would_run { 1 } else { 2 };
        }
    };
    if let Some(TestCommand::Surface { strict }) = args.command {
        if args.lock_status
            || args.would_run
            || args.config.is_some()
            || args.wait_seconds.is_some()
            || args.mode != "full"
            || args.since.is_some()
            || args.all
            || !args.only.is_empty()
        {
            eprintln!("codeflow test surface: gate options do not apply to a surface report");
            return 2;
        }
        return surface::run(&root, strict || args.strict);
    }
    if args.lock_status {
        return print_lock_status(&root);
    }
    if args.would_run {
        return print_would_run(&root, &args.mode);
    }
    let _lock = match guard_gate(&root, &args.mode, args.config.as_deref(), args.wait_seconds) {
        Ok(lock) => lock,
        Err(message) => {
            eprintln!("codeflow test: refused: {message}");
            return 1;
        }
    };

    match run_gate_with_options(
        &root,
        &args.mode,
        &GateOptions {
            since: args.since.clone(),
            all: args.all,
            only: args.only.clone(),
            config: args.config.clone(),
            heavy_wait_seconds: args.wait_seconds,
        },
    ) {
        Ok(GateOutcome::NoTargets { reason }) => nothing_ran(args, &reason),
        Ok(GateOutcome::Completed {
            results,
            passed,
            coverage,
            skipped,
            evidence_skipped,
            complete,
            ..
        }) => {
            use codeflow_core::terminal::{stdout_style, Line, Sign};
            let style = stdout_style();
            for result in &results {
                print_target(result, style);
            }
            print_coverage_report(&coverage);
            let verdict = if !passed {
                Sign::Failed.token(style)
            } else if results.is_empty() || !skipped.is_empty() {
                Sign::NeedsYou.with_word("Not complete", style)
            } else {
                Sign::Approved.with_word("Passed", style)
            };
            let mut summary = Line::new();
            summary.text("test gate: ");
            summary.token(&verdict);
            summary.text(&format!(
                " (executed {}; skipped {}{})",
                results.len(),
                skipped.len(),
                evidence_suffix(results.len(), skipped.len(), complete)
            ));
            println_line!(summary);
            if passed && args.strict && (results.is_empty() || evidence_skipped > 0) {
                2
            } else {
                i32::from(!passed)
            }
        }
        Err(e) => {
            eprintln!("codeflow test: {e}", e = crate::cmd::shown(&e));
            1
        }
    }
}

/// Answer `--would-run`: one target name a line, or exit 3 for none. A
/// codeflow that does not know the option ends with 2, so 2 is no answer.
/// Takes no lock.
fn print_would_run(root: &std::path::Path, mode: &str) -> i32 {
    match runnable_targets(root, mode) {
        Ok(names) if names.is_empty() => {
            eprintln!("codeflow test: no target would run here in mode {mode}");
            3
        }
        Ok(names) => {
            for name in names {
                println!("{}", codeflow_core::git::display_text(&name));
            }
            0
        }
        Err(error) => {
            eprintln!("codeflow test: {error}", error = crate::cmd::shown(&error));
            1
        }
    }
}

fn print_lock_status(root: &std::path::Path) -> i32 {
    match gate_lock_status(root) {
        Ok(lines) => {
            if lines.is_empty() {
                println!("no gate lock locations");
            }
            for line in lines {
                println!("{line}");
            }
            0
        }
        Err(error) => {
            eprintln!("codeflow test: {error}");
            1
        }
    }
}

fn evidence_suffix(executed: usize, skipped: usize, complete: bool) -> &'static str {
    if executed == 0 || skipped != 0 {
        "; not complete"
    } else if complete {
        ""
    } else {
        "; not full-gate evidence"
    }
}

/// The loud no-op of a run with nothing to execute (AC #7): a banner in
/// every mode, exit 0 by default (bootstrap stays green) and 2 under
/// `--strict`, so a scripted caller never reads "ran nothing" as passed.
fn nothing_ran(args: &TestArgs, reason: &str) -> i32 {
    // AC #7: no stack = loud no-op. The banner is unmissable in both
    // modes. Default exits 0 (bootstrap/early-setup stays green);
    // `--strict` exits non-zero so a scripted/unattended caller cannot
    // mistake "ran nothing" for "passed".
    eprintln!("==============================================================");
    let mut warn_line = codeflow_core::terminal::Line::new();
    warn_line.token(
        &codeflow_core::terminal::Sign::NeedsYou
            .with_word("Warning", codeflow_core::terminal::stderr_style()),
    );
    warn_line.text(&format!(
        ": codeflow test had nothing to run: {}.",
        crate::cmd::shown(&reason)
    ));
    eprintln_line!(warn_line);
    eprintln!("test gate: executed 0; skipped 0; not complete");
    eprintln!("         No tests were executed. This is NOT a green test run.");
    if let Some(config) = &args.config {
        eprintln!(
            "         Add a target for this mode to {}, the config --config names.",
            crate::cmd::shown(&config.display().to_string())
        );
    } else {
        eprintln!("         Configure .codeflow/test-config.json or add a");
        eprintln!("         supported stack (cargo, vitest/jest, go, pytest).");
    }
    if args.strict {
        eprintln!("         --strict: exiting non-zero so no script reads this as green.");
    }
    eprintln!("==============================================================");
    // Distinct from a failed gate (exit 1): 2 == "nothing ran".
    if args.strict {
        2
    } else {
        0
    }
}

/// TSK-134 guards, checked before any target runs: a gate that runs cargo
/// warns about a `CARGO_TARGET_DIR` outside the worktree, a full run that
/// requires a gate grant refuses without a valid one, and essential or
/// full mode takes a heavy-run slot (held until the returned value drops).
/// Other heavy runs never refuse it (TSK-1145); a host-exclusive target
/// holding the host makes it wait up to the run's bound, then refuse.
fn guard_gate(
    root: &std::path::Path,
    mode: &str,
    config: Option<&std::path::Path>,
    wait_seconds: Option<u64>,
) -> Result<Option<GateLock>, String> {
    if gate_uses_cargo(root, mode, config) {
        let cwd = std::env::current_dir().unwrap_or_else(|_| root.to_path_buf());
        let value = std::env::var_os("CARGO_TARGET_DIR");
        if let Some(warning) = check_cargo_target_dir(root, &cwd, value.as_deref()) {
            eprintln!("codeflow test: warning: {warning}");
        }
    }
    if let Some(admitted) = check_gate_grant(root, mode)? {
        eprintln!("codeflow test: {admitted}");
    }
    if mode != "full" && mode != "essential" {
        return Ok(None);
    }
    let dirs = lock_dirs(root, codeflow_home().as_deref()).map_err(|error| {
        format!("gate lock unavailable: cannot discover repository: {error}; repair repository metadata, then rerun `codeflow doctor --check permissions`")
    })?;
    let wait = std::time::Duration::from_secs(wait_seconds.unwrap_or(0));
    let start = std::time::Instant::now();
    let mut announced = false;
    let lock = loop {
        match acquire_gate_lock(&dirs, root, mode) {
            Ok(lock) => break lock,
            Err(held) if held.exclusive && start.elapsed() < wait => {
                if !announced {
                    announced = true;
                    eprintln!("codeflow test: waiting up to {}s: {held}", wait.as_secs());
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(held) => {
                let mut message = held.to_string();
                if message.contains("gate lock unavailable") {
                    message.push_str(
                        "; `codeflow doctor --check permissions` names each directory the gate must write, \
                         and inside the Claude Code sandbox the one to add to `sandbox.filesystem.allowWrite`",
                    );
                }
                return Err(message);
            }
        }
    };
    for note in &lock.notes {
        eprintln!("codeflow test: {note}");
    }
    Ok(Some(lock))
}

/// A failed target's detail: its error, the parsed failure summary FIRST
/// (failing test IDs, `file:line`, counts) so the signal sits above the raw
/// scrollback, then its captured output, every line indented (TSK-388).
fn print_failure(r: &codeflow_core::testing::gate::GateTargetResult) {
    if let Some(err) = &r.error {
        eprintln!("  error: {err}", err = crate::cmd::shown(&err));
    }
    // Parsed failure summary FIRST — failing test IDs + file:line
    // + counts — so the signal sits above the raw scrollback.
    // Absent when no report artifact exists (raw output is then
    // the only detail).
    if let Some(report) = &r.report {
        print_failure_report(report);
    }
    let stdout = r.stdout.trim();
    if !stdout.is_empty() {
        // Relayed output: every line indented (TSK-388).
        eprintln!("  stdout:\n{}", codeflow_core::git::display_relay(stdout));
    }
    let stderr = r.stderr.trim();
    if !stderr.is_empty() {
        eprintln!("  stderr:\n{}", codeflow_core::git::display_relay(stderr));
    }
}

/// Print the parsed failure summary (counts + failing test IDs + `file:line`)
/// for a failed target, above its raw stdout/stderr.
fn print_failure_report(report: &FailureReport) {
    use codeflow_core::terminal::{stderr_style, Line, Sign};
    let fail_tok = Sign::Failed.token(stderr_style());
    eprintln!(
        "  {} passed, {} failed, {} skipped ({} total)",
        report.passed, report.failed, report.skipped, report.total
    );
    for f in &report.failures {
        let mut line = Line::new();
        line.text("  ");
        line.token(&fail_tok);
        match &f.location {
            Some(loc) => line.text(&format!(
                " {} ({})",
                codeflow_core::git::display_text(&f.id),
                crate::cmd::shown(loc)
            )),
            None => line.text(&format!(" {}", codeflow_core::git::display_text(&f.id))),
        };
        eprintln_line!(line);
        if let Some(msg) = &f.message {
            eprintln!("         {}", crate::cmd::shown(msg));
        }
    }
}

/// `codeflow test setup`: deterministic, offline config mechanics over root
/// detection, release-embedded templates, and explicit target append.
fn run_setup(args: &SetupArgs) -> i32 {
    let root = match super::repo_root() {
        Ok(root) => root,
        Err(error) => {
            eprintln!("codeflow: {error}", error = crate::cmd::shown(&error));
            return 2;
        }
    };
    if args.list_templates {
        for name in crate::embedded::test_template_names() {
            let content = match crate::embedded::read_test_template(&name) {
                Ok(Some(content)) => content,
                Ok(None) => {
                    eprintln!("codeflow test setup: listed template {name} is absent");
                    return 1;
                }
                Err(error) => {
                    eprintln!(
                        "codeflow test setup: {error}",
                        error = crate::cmd::shown(&error)
                    );
                    return 1;
                }
            };
            let description = setup::template_description(&content);
            println!("{name}  — {description}");
        }
        return 0;
    }

    if let Some(name) = &args.template {
        let loaded = match crate::embedded::read_test_template(name) {
            Ok(loaded) => loaded,
            Err(error) => {
                eprintln!(
                    "codeflow test setup: {error}",
                    error = crate::cmd::shown(&error)
                );
                return 1;
            }
        };
        let Some(content) = loaded else {
            eprintln!(
                "codeflow test setup: template {name:?} not found; run `codeflow test setup --list-templates`"
            );
            return 1;
        };
        return match setup::run_template_content(&root, name, &content, args.replace) {
            Ok(SetupResult::Written) => {
                println!("Next: run `codeflow test --mode essential` to try it.");
                0
            }
            Ok(SetupResult::WrittenNoTargets | SetupResult::Aborted) => 0,
            Err(SetupError::ConfigExists(path)) => {
                eprintln!(
                    "codeflow test setup: {} already exists; inspect it or rerun this template with --replace",
                    codeflow_core::git::display_path(&path)
                );
                1
            }
            Err(error) => {
                eprintln!(
                    "codeflow test setup: {error}",
                    error = crate::cmd::shown(&error)
                );
                1
            }
        };
    }

    if args.add_target {
        return match setup::run_add_target(&root, &TerminalPromptProvider) {
            Ok(SetupResult::Written | SetupResult::WrittenNoTargets | SetupResult::Aborted) => 0,
            Err(error) => {
                eprintln!(
                    "codeflow test setup: {error}",
                    error = crate::cmd::shown(&error)
                );
                1
            }
        };
    }

    match setup::run_auto(&root) {
        Ok(SetupResult::Written) => {
            println!("Next: run `codeflow test --mode essential` to try it.");
            0
        }
        // Zero-detection: run_auto already printed the honest "no stack
        // detected" line; nothing to run yet, so don't suggest it.
        // (`run_auto` never aborts, but the arm stays exhaustive.)
        Ok(SetupResult::WrittenNoTargets | SetupResult::Aborted) => 0,
        Err(SetupError::ConfigExists(path)) => {
            // Idempotent: a real, populated config is never overwritten.
            println!(
                "{} already has targets — leaving it unchanged.",
                codeflow_core::git::display_path(&path)
            );
            0
        }
        Err(e) => {
            eprintln!("codeflow test setup: {e}", e = crate::cmd::shown(&e));
            1
        }
    }
}

/// Print the coverage summary. Configured thresholds and missing required data
/// contribute to the gate verdict in the testing engine.
fn print_coverage_report(reports: &[CoverageReport]) {
    if reports.is_empty() {
        return;
    }
    println!("coverage:");
    for r in reports {
        if let Some(note) = &r.note {
            println!(
                "  {}: {}",
                codeflow_core::git::display_text(&r.target),
                codeflow_core::git::display_line(note)
            );
            continue;
        }
        let overall = r
            .overall_percent
            .map_or_else(|| "n/a".to_string(), |p| format!("{p:.1}%"));
        let exceptions = if r.exceptions_applied > 0 {
            format!(" ({} exception(s))", r.exceptions_applied)
        } else {
            String::new()
        };
        println!(
            "  {}: {overall} overall — {} pass, {} fail{exceptions}",
            codeflow_core::git::display_text(&r.target),
            r.thresholds_passed,
            r.thresholds_failed,
        );
        for (file, pct, threshold) in &r.failing_files {
            let file = codeflow_core::git::display_line(file);
            println!("    below threshold: {file} {pct:.1}% < {threshold}");
        }
    }
}
