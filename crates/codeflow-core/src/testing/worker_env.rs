//! The variables that carry a reserved command's job count to the programs it
//! starts: cargo, nextest, the shell oracle and Go.
//!
//! A smaller number that is set already stays. Everything else, a larger
//! number, a word such as `num-cpus` or a value the program would not
//! understand, is replaced, so that no variable raises the count.

use std::ffi::OsString;

/// The variables a reserved command runs with, and their values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerEnv {
    pub cargo: usize,
    pub nextest: usize,
    pub rust_tests: usize,
    pub oracle: usize,
    pub go: usize,
    /// `GOFLAGS` with its job counts lowered, when it holds a larger one.
    goflags: Option<String>,
}

impl WorkerEnv {
    /// The limits for `jobs` jobs on `processors` processors. `nextest` says
    /// that the command runs nextest, whose tests already run side by side,
    /// so the oracle inside each gets one worker. `read` reads a variable of
    /// the environment the command starts from.
    #[must_use]
    pub fn new(
        jobs: usize,
        processors: usize,
        nextest: bool,
        read: impl Fn(&str) -> Option<OsString>,
    ) -> Self {
        let read = |name: &str| read(name).and_then(|value| value.into_string().ok());
        // Cargo and nextest read a negative number as "all but so many".
        let counted = |name: &str, limit: usize| {
            let set = read(name).and_then(|value| value.trim().parse::<i64>().ok());
            match set {
                Some(0) | None => limit,
                Some(set) if set < 0 => {
                    let left = usize::try_from(set.unsigned_abs())
                        .map_or(0, |kept| processors.saturating_sub(kept));
                    limit.min(left.max(1))
                }
                Some(set) => limit.min(usize::try_from(set).unwrap_or(limit)),
            }
        };
        let plain = |name: &str, limit: usize| {
            read(name)
                .and_then(|value| value.trim().parse::<usize>().ok())
                .filter(|&set| set > 0)
                .map_or(limit, |set| limit.min(set))
        };
        Self {
            cargo: counted("CARGO_BUILD_JOBS", jobs),
            nextest: counted("NEXTEST_TEST_THREADS", jobs),
            // Several test programs can run at once, so each gets one thread.
            rust_tests: 1,
            oracle: plain("CODEFLOW_ORACLE_WORKERS", if nextest { 1 } else { jobs }),
            go: plain("GOMAXPROCS", jobs),
            goflags: read("GOFLAGS").and_then(|flags| lowered_goflags(&flags, jobs)),
        }
    }

    /// Each variable with its value, for the command's environment.
    #[must_use]
    pub fn vars(&self) -> Vec<(&'static str, String)> {
        let mut vars = vec![
            ("CARGO_BUILD_JOBS", self.cargo.to_string()),
            ("NEXTEST_TEST_THREADS", self.nextest.to_string()),
            ("RUST_TEST_THREADS", self.rust_tests.to_string()),
            ("CODEFLOW_ORACLE_WORKERS", self.oracle.to_string()),
            // Go also takes this number for `-p` and `-parallel` when neither
            // is given.
            ("GOMAXPROCS", self.go.to_string()),
        ];
        if let Some(flags) = &self.goflags {
            vars.push(("GOFLAGS", flags.clone()));
        }
        vars
    }
}

/// `flags` with each `-p=N` and `-parallel=N` above `jobs` lowered to it, or
/// `None` when nothing is above. Every other character stays as it is.
fn lowered_goflags(flags: &str, jobs: usize) -> Option<String> {
    let mut changed = false;
    let lowered: Vec<String> = flags
        .split(' ')
        .map(|flag| {
            let Some((name, count)) = flag.split_once('=') else {
                return flag.to_string();
            };
            let counts_jobs = matches!(name, "-p" | "--p" | "-parallel" | "--parallel");
            if counts_jobs && count.parse::<usize>().is_ok_and(|count| count > jobs) {
                changed = true;
                format!("{name}={jobs}")
            } else {
                flag.to_string()
            }
        })
        .collect();
    changed.then(|| lowered.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(jobs: usize, set: &[(&str, &str)]) -> std::collections::BTreeMap<&'static str, String> {
        WorkerEnv::new(jobs, 10, false, |name| {
            set.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(value))
        })
        .vars()
        .into_iter()
        .collect()
    }

    const COUNTED: [&str; 4] = [
        "CARGO_BUILD_JOBS",
        "NEXTEST_TEST_THREADS",
        "CODEFLOW_ORACLE_WORKERS",
        "GOMAXPROCS",
    ];

    #[test]
    fn an_empty_environment_gets_the_limit_in_every_variable() {
        let vars = env(3, &[]);
        for name in COUNTED {
            assert_eq!(vars[name], "3", "{name}");
        }
        assert_eq!(vars["RUST_TEST_THREADS"], "1");
        assert!(!vars.contains_key("GOFLAGS"));
    }

    #[test]
    fn a_smaller_number_stays_and_a_larger_one_is_lowered() {
        for name in COUNTED {
            assert_eq!(env(3, &[(name, "2")])[name], "2", "{name}");
            assert_eq!(env(3, &[(name, "3")])[name], "3", "{name}");
            assert_eq!(env(3, &[(name, "64")])[name], "3", "{name}");
        }
    }

    #[test]
    fn a_value_that_is_no_count_does_not_lift_the_limit() {
        for name in COUNTED {
            for value in ["", "0", "all", "num-cpus", "default", "2.5"] {
                assert_eq!(env(3, &[(name, value)])[name], "3", "{name}={value}");
            }
            let huge = "9".repeat(40);
            assert_eq!(env(3, &[(name, &huge)])[name], "3", "{name}");
        }
    }

    /// On ten processors "all but nine" is one job, "all but two" is eight.
    #[test]
    fn a_negative_number_counts_down_from_the_processors() {
        for name in ["CARGO_BUILD_JOBS", "NEXTEST_TEST_THREADS"] {
            assert_eq!(env(3, &[(name, "-9")])[name], "1", "{name}");
            assert_eq!(env(3, &[(name, "-50")])[name], "1", "{name}");
            assert_eq!(env(3, &[(name, "-2")])[name], "3", "{name}");
        }
        assert_eq!(env(3, &[("GOMAXPROCS", "-9")])["GOMAXPROCS"], "3");
    }

    #[test]
    fn go_flags_keep_everything_but_a_larger_count() {
        let flags = |value| env(2, &[("GOFLAGS", value)]).get("GOFLAGS").cloned();
        assert_eq!(
            flags("-mod=vendor -p=8  -parallel=16 '-ldflags=-s -w'").as_deref(),
            Some("-mod=vendor -p=2  -parallel=2 '-ldflags=-s -w'")
        );
        // Nothing to lower: the variable is not set again.
        for value in [
            "",
            "-p=1",
            "-mod=vendor -parallel=2",
            "-p=many",
            "-tags=p=9",
        ] {
            assert_eq!(flags(value), None, "{value}");
        }
    }

    #[test]
    fn the_oracle_inside_nextest_gets_one_worker() {
        let limits = WorkerEnv::new(4, 10, true, |_| None);
        assert_eq!((limits.nextest, limits.oracle), (4, 1));
    }

    #[cfg(unix)]
    #[test]
    fn a_value_that_is_not_text_does_not_lift_the_limit() {
        use std::os::unix::ffi::OsStringExt as _;
        let limits = WorkerEnv::new(2, 10, false, |_| Some(OsString::from_vec(vec![0xff])));
        assert_eq!((limits.cargo, limits.nextest, limits.go), (2, 2, 2));
    }
}
