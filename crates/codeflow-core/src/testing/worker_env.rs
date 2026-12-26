//! The variables that carry a reserved command's job count to the programs it
//! starts: cargo, nextest, the shell oracle and Go.
//!
//! A smaller number that is set already stays. Everything else, a larger
//! number, a word such as `num-cpus` or a value the program would not
//! understand, is replaced, so that none of these variables raises the count.
//!
//! The number is handed over, not enforced: a program's own option, such as
//! `cargo --jobs` or Go's `-p`, goes before its variable. `GOFLAGS` can hold
//! such an option and is never changed.

use std::ffi::OsString;

/// The variables a reserved command runs with, and their values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerEnv {
    pub cargo: usize,
    pub nextest: usize,
    pub rust_tests: usize,
    pub oracle: usize,
    pub go: usize,
    /// `GOFLAGS` holds a `-p`, which goes before `go`.
    go_has_its_own: bool,
}

impl WorkerEnv {
    /// The numbers for `jobs` jobs on `processors` processors. `nextest` says
    /// that the command runs nextest, whose tests already run side by side,
    /// so the oracle inside each gets one worker. `raw` reads a variable of
    /// the environment the command starts from.
    #[must_use]
    pub fn new(
        jobs: usize,
        processors: usize,
        nextest: bool,
        raw: impl Fn(&str) -> Option<OsString>,
    ) -> Self {
        let read = |name: &str| raw(name).and_then(|value| value.into_string().ok());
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
            go: plain(GO_JOBS, jobs),
            go_has_its_own: raw("GOFLAGS")
                .is_some_and(|flags| sets_go_jobs(&flags.to_string_lossy())),
        }
    }

    /// Each variable with its value, for the command's environment.
    #[must_use]
    pub fn vars(&self) -> Vec<(&'static str, String)> {
        vec![
            ("CARGO_BUILD_JOBS", self.cargo.to_string()),
            ("NEXTEST_TEST_THREADS", self.nextest.to_string()),
            ("RUST_TEST_THREADS", self.rust_tests.to_string()),
            ("CODEFLOW_ORACLE_WORKERS", self.oracle.to_string()),
            // The default of Go's own `-p` and `-parallel`.
            (GO_JOBS, self.go.to_string()),
        ]
    }

    /// The variables in words, for the line before the start. Go's is left
    /// out when `GOFLAGS` holds a `-p`, which Go takes before it.
    #[must_use]
    pub fn handed_over(&self) -> String {
        let named: Vec<String> = self
            .vars()
            .into_iter()
            .filter(|(name, _)| *name != GO_JOBS || !self.go_has_its_own)
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        named.join(", ")
    }
}

const GO_JOBS: &str = "GOMAXPROCS";

/// Whether `flags`, the text of `GOFLAGS`, may hold a `-p`. A word inside a
/// quoted value can look like one too; then no number is named, which is
/// never wrong.
fn sets_go_jobs(flags: &str) -> bool {
    flags.split_whitespace().any(|word| {
        let word = word.trim_start_matches(['\'', '"']);
        let name = word.split('=').next().unwrap_or_default();
        matches!(name, "-p" | "--p")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(jobs: usize, set: &[(&str, &str)]) -> std::collections::BTreeMap<&'static str, String> {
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
        let vars = vars(3, &[]);
        for name in COUNTED {
            assert_eq!(vars[name], "3", "{name}");
        }
        assert_eq!(vars["RUST_TEST_THREADS"], "1");
        assert!(!vars.contains_key("GOFLAGS"));
    }

    #[test]
    fn a_smaller_number_stays_and_a_larger_one_is_lowered() {
        for name in COUNTED {
            assert_eq!(vars(3, &[(name, "2")])[name], "2", "{name}");
            assert_eq!(vars(3, &[(name, "3")])[name], "3", "{name}");
            assert_eq!(vars(3, &[(name, "64")])[name], "3", "{name}");
        }
    }

    #[test]
    fn a_value_that_is_no_count_does_not_lift_the_limit() {
        for name in COUNTED {
            for value in ["", "0", "all", "num-cpus", "default", "2.5"] {
                assert_eq!(vars(3, &[(name, value)])[name], "3", "{name}={value}");
            }
            let huge = "9".repeat(40);
            assert_eq!(vars(3, &[(name, &huge)])[name], "3", "{name}");
        }
    }

    /// On ten processors "all but nine" is one job, "all but two" is eight.
    #[test]
    fn a_negative_number_counts_down_from_the_processors() {
        for name in ["CARGO_BUILD_JOBS", "NEXTEST_TEST_THREADS"] {
            assert_eq!(vars(3, &[(name, "-9")])[name], "1", "{name}");
            assert_eq!(vars(3, &[(name, "-50")])[name], "1", "{name}");
            assert_eq!(vars(3, &[(name, "-2")])[name], "3", "{name}");
        }
        assert_eq!(vars(3, &[("GOMAXPROCS", "-9")])["GOMAXPROCS"], "3");
    }

    #[test]
    fn go_flags_are_never_set_and_their_p_leaves_the_number_unsaid() {
        for (flags, own) in [
            ("-p=8", true),
            ("-mod=vendor\t--p=0x20", true),
            ("\"-p=8\"", true),
            ("'-ldflags=-s -w' '-p=1'", true),
            ("", false),
            ("-parallel=16", false),
            ("-pgo=off -tags=p", false),
        ] {
            let limits = WorkerEnv::new(2, 10, false, |name| {
                (name == "GOFLAGS").then(|| OsString::from(flags))
            });
            assert!(limits.vars().iter().all(|(name, _)| *name != "GOFLAGS"));
            assert!(limits.vars().contains(&("GOMAXPROCS", "2".to_string())));
            assert_eq!(limits.handed_over().contains("GOMAXPROCS"), !own, "{flags}");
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
