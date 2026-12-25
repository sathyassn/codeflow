//! Direct heavy commands share the host by the gate's capacity admission:
//! they take a heavy-run slot, never wait for other heavy runs, and use
//! fewer jobs when more runs share the host than its job budget holds.
use clap::Args;
use codeflow_core::testing::{
    capacity, gate_guard::acquire_project_gate_lock, runner::run_reserved_command,
};
use std::ffi::OsString;
use std::time::{Duration, Instant};

#[derive(Args)]
pub struct ReserveArgs {
    /// Number of jobs handed to the command's programs through their
    /// environment. Without it, a quarter of the processors, at least one. A
    /// number above what a heavy run gets here is lowered to that. A program's
    /// own option and the settings of `codeflow test` go before it.
    #[arg(long, value_parser = at_least_one)]
    pub jobs: Option<usize>,
    /// Maximum seconds to wait while a host-exclusive target holds the host.
    /// Zero refuses immediately. Other heavy runs never make a reserve wait.
    #[arg(long, default_value_t = 0)]
    pub wait_seconds: u64,
    /// Stop the command and its descendants after this many seconds.
    #[arg(long, default_value_t = 3600)]
    pub timeout_seconds: u64,
    /// Executable and exact arguments, following --.
    #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
    pub command: Vec<OsString>,
}

fn at_least_one(text: &str) -> Result<usize, String> {
    match text.parse() {
        Ok(0) => Err("a command needs at least one job".to_string()),
        Ok(jobs) => Ok(jobs),
        Err(error) => Err(format!("not a number of jobs: {error}")),
    }
}

pub fn run(args: &ReserveArgs) -> i32 {
    let root = match super::repo_root() {
        Ok(root) => root,
        Err(error) => {
            eprintln!("codeflow reserve: {error}");
            return 1;
        }
    };
    let config_path = root.join(".codeflow/test-config.json");
    let execution = match codeflow_core::testing::config::load_test_config(&config_path) {
        Ok(config) => config.execution,
        Err(codeflow_core::testing::error::TestingError::ConfigNotFound(_)) => {
            codeflow_core::testing::config::ExecutionConfig::default()
        }
        Err(error) => {
            eprintln!("codeflow reserve: {error}");
            return 1;
        }
    };
    let start = Instant::now();
    let wait = Duration::from_secs(args.wait_seconds);
    let mut announced = false;
    let lock = loop {
        match acquire_project_gate_lock(&root, "reserve") {
            Ok(lock) => break lock,
            Err(message) => {
                if !message.contains("host-exclusive") || start.elapsed() >= wait {
                    eprintln!("codeflow reserve: refused: {message}");
                    return 1;
                }
                if !announced {
                    announced = true;
                    eprintln!(
                        "codeflow reserve: waiting up to {}s: {message}",
                        args.wait_seconds
                    );
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    };
    for note in &lock.notes {
        eprintln!("codeflow reserve: {note}");
    }
    let host = capacity::host_jobs(execution.host_jobs);
    // Always bounded by the host's job budget, the first run included
    // (R483-05); `worker_budget` only caps it further.
    let most = capacity::most_jobs(host, execution.worker_budget);
    let processors = capacity::processors(execution.host_jobs);
    let wanted = args
        .jobs
        .unwrap_or_else(|| capacity::default_jobs(processors));
    let width = wanted.min(most);
    let jobs = capacity::run_jobs(host, Some(width), lock.runs);
    // Said on every run and before the start, so nobody has to guess why a
    // command takes the time it takes.
    match args.jobs {
        None => eprintln!(
            "codeflow reserve: default jobs={width} on {processors} processors; `--jobs` asks for another number, up to {most}"
        ),
        Some(asked) if asked > most => eprintln!(
            "codeflow reserve: --jobs {asked} is above the {most} jobs a command can be given here; jobs={width}"
        ),
        Some(_) => eprintln!("codeflow reserve: asked for jobs={width}"),
    }
    if jobs < width {
        eprintln!(
            "codeflow reserve: {} heavy runs share this host's {host} jobs; this command is given {jobs}",
            lock.runs
        );
    }
    let cwd = std::env::current_dir().unwrap_or(root);
    match run_reserved_command(
        &args.command,
        &cwd,
        Duration::from_secs(args.timeout_seconds),
        jobs,
    ) {
        Ok(result) => {
            print!("{}", result.stdout);
            eprint!("{}", result.stderr);
            if result.exit_code < 0 {
                1
            } else {
                result.exit_code
            }
        }
        Err(error) => {
            eprintln!("codeflow reserve: {error}");
            1
        }
    }
}
