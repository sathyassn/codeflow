//! The saved-state pass (TSK-1461): the whole-corpus differential first,
//! then the scope rows, the controls, the identity and readings rows, and
//! the writes each location and variable refuses through both hooks.

use super::*;
use crate::hooks::policy::PolicyLevel;
use crate::hooks::sandbox_state::Outcome;
use crate::portable_path::slashed;
use crate::security::startup::RULE;

/// A home and a project in a temporary folder.
struct Fixture {
    _dir: tempfile::TempDir,
    home: PathBuf,
    project: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        // These tests require an ordinary removal target. A macOS account's
        // temporary path under /var can also trigger the system-directory rule.
        #[cfg(target_os = "macos")]
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        #[cfg(not(target_os = "macos"))]
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let project = dir.path().join("home/work/project");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        Self {
            _dir: dir,
            home,
            project,
        }
    }

    /// The locations for this fixture's home, with no variable set.
    fn places(&self) -> Places {
        Places {
            startup: StartupEnv {
                home: Some(self.home.clone()),
                ..StartupEnv::default()
            },
            ..Places::default()
        }
    }

    /// The pass's messages for `command` run in the project.
    fn pass(&self, command: &str) -> Vec<String> {
        self.pass_with(command, &self.places())
    }

    fn pass_with(&self, command: &str, places: &Places) -> Vec<String> {
        pass_in(command, &self.project, places)
    }

    /// What exec-guard finds for `command` run in the project, the hook
    /// reading `places` as its environment.
    fn exec(&self, command: &str, places: &Places) -> Vec<Violation> {
        fixed(places.clone(), || exec_judge(command, &self.project))
    }

    /// What git-guard finds for `command` run in the project, the hook
    /// reading `places` as its environment.
    fn git(&self, command: &str, places: &Places) -> Vec<Violation> {
        fixed(places.clone(), || git_judge(command, &self.project))
    }
}

fn mkdir(path: &Path) {
    std::fs::create_dir_all(path).unwrap();
}

fn pass_in(command: &str, cwd: &Path, places: &Places) -> Vec<String> {
    evaluate(command, cwd, places)
        .into_iter()
        .map(|finding| {
            assert_eq!(finding.rule, RULE, "{command}");
            assert!(finding.level_fixed, "{command}");
            finding.message
        })
        .collect()
}

fn exec_judge(command: &str, cwd: &Path) -> Vec<Violation> {
    exec_judge_with(command, cwd, &Outcome::Relaxed)
}

fn exec_judge_with(command: &str, cwd: &Path, outcome: &Outcome) -> Vec<Violation> {
    crate::hooks::exec_guard::evaluate_ruled(
        command,
        true,
        &crate::hooks::policy::SecuritySection::default(),
        PolicyLevel::Block,
        cwd,
        cwd,
        outcome,
    )
}

fn git_judge(command: &str, cwd: &Path) -> Vec<Violation> {
    let policy = crate::hooks::policy::GitPolicy::default();
    let context = crate::hooks::git_guard::GuardContext {
        policy: &policy,
        current_branch: "task/x",
        integrate_token: false,
        pr_base_lookup: None,
        dir_target_lookup: None,
        alias_lookup: None,
        branch_lookup: None,
        discard_lookup: Some(&|_| Ok(None)),
        root_checkout: None,
    };
    crate::hooks::git_guard::evaluate_report_at(command, &context, cwd).violations
}

/// The saved-state findings among `found`.
fn saved(found: &[Violation]) -> Vec<String> {
    found
        .iter()
        .filter(|v| v.rule == RULE && v.message.contains("saved shell state"))
        .map(|v| v.message.clone())
        .collect()
}

/// A finding as the differential compares it.
fn shown_findings(found: &[Violation]) -> Vec<String> {
    found
        .iter()
        .map(|v| format!("{} {:?} {}", v.rule, v.level, v.message))
        .collect()
}

// ---------------------------------------------------------------------------
// The whole-corpus differential
// ---------------------------------------------------------------------------

/// Every command of the guard corpus: the forms `guard_forms` pins, the
/// text-guard invariant's payloads, and the lines of the hook tests that
/// name a configuration folder beside saved state, with the directory each
/// runs in.
fn corpus(t: &Path) -> Vec<(String, PathBuf)> {
    use crate::security::guard_forms as forms;
    let repo = t.join("repo");
    let mut out: Vec<(String, PathBuf)> = Vec::new();
    let mut add = |command: &str| out.push((command.to_string(), repo.clone()));
    for (a, b) in forms::COMPOSED_PAIRS
        .iter()
        .chain(forms::REVIEW_SYMLINK_PROBES)
        .chain(forms::PACKAGE_RUNNER_PAIRS)
        .chain(forms::HELP_PAIRS)
    {
        add(a);
        add(b);
    }
    for command in forms::ROOTED_DELETIONS
        .iter()
        .chain(forms::RUN_TIME_PROJECT_DELETIONS)
        .chain(forms::PROJECT_DELETIONS)
        .chain(forms::NESTINGS)
        .chain(forms::SPACED_INPUT_FORMS)
    {
        add(command);
    }
    for (_, command, _) in forms::REVIEW_PROBES {
        add(command);
    }
    for (_, command, _) in forms::REVIEW_ROUND_TWO_PROBES
        .iter()
        .chain(forms::REVIEW_ROUND_THREE_PROBES)
        .chain(forms::REVIEW_ROUND_FOUR_PROBES)
    {
        add(command);
    }
    for (command, _) in forms::XARGS_OPTION_FORMS {
        add(command);
    }
    let root = slashed(&repo);
    for command in [
        format!("HOME={root}; git clone https://example.test/x/y.git ~/.claude/skills/x"),
        format!("export HOME={root}; git clone https://example.test/x/y.git ~/.claude/skills/x"),
        format!("HOME={root}; rm -rf ~/.claude"),
        format!("HOME={root}; printf x > ~/.claude/settings.json"),
        format!("HOME={root}; printf x > \"$HOME/.claude/settings.json\""),
        format!("HOME={root}; git init ~/.claude/x"),
        "HOME=$UNPROVEN; git clone https://example.test/x/y.git ~/scratch/y".to_string(),
        "HOME=/zz PATH=\"$HOME/bin:$PATH\" git status".to_string(),
        format!("HOME={root} bash -c 'rm -rf ~/.claude'"),
        format!("HOME={root}; python3 tool.py ~/.claude/settings.json"),
        "printf x > ~/.claude/settings.json".to_string(),
        "printf x > ~/.claude/notes.md".to_string(),
        "cp a.json ~/.claude/settings.json".to_string(),
        "rm -rf ~/.claude/projects".to_string(),
        "rm -rf ~/.claude".to_string(),
        "git clone https://example.test/x/y.git ~/.claude/skills/x".to_string(),
        "echo x >> ~/.codex/config.toml".to_string(),
        "cp t.toml ~/.config/herdr-core/config.toml".to_string(),
        "tar -xf a.tar -C ~/.claude/skills".to_string(),
    ] {
        add(&command);
    }
    let rows: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(invariant().join("rows.json")).unwrap())
            .unwrap();
    let root = slashed(t);
    for row in rows.as_array().unwrap() {
        let command = row["command"].as_str().unwrap().replace("@T@", &root);
        let cwd = row["cwd"].as_str().unwrap().replace("@T@", &root);
        out.push((command, PathBuf::from(cwd)));
    }
    out
}

fn invariant() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../codeflow-cli/tests/fixtures/text-guard-invariant")
}

/// Rebuild the invariant's fixture tree under `t`: its folders, files and
/// links, without a repository.
fn invariant_tree(t: &Path) {
    let tree: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(invariant().join("tree.json")).unwrap())
            .unwrap();
    std::fs::create_dir_all(t.join("repo")).unwrap();
    std::fs::create_dir_all(t.join("home")).unwrap();
    for item in tree.as_array().unwrap() {
        let at = t.join(item["path"].as_str().unwrap());
        if let Some(parent) = at.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        match item["kind"].as_str().unwrap() {
            "dir" => std::fs::create_dir_all(&at).unwrap(),
            "file" => std::fs::write(&at, item["text"].as_str().unwrap_or_default()).unwrap(),
            "link" => {
                #[cfg(unix)]
                std::os::unix::fs::symlink(item["target"].as_str().unwrap(), &at).unwrap();
            }
            _ => {}
        }
    }
}

/// Whether `on` is `off` followed only by saved-state findings.
fn only_appended(off: &[String], on: &[String]) -> bool {
    on.get(..off.len()) == Some(off)
        && on[off.len()..]
            .iter()
            .all(|f| f.starts_with(&format!("{RULE} ")))
}

fn with_corpus_fixture<R>(t: &Path, f: impl FnOnce() -> R) -> R {
    mkdir(&t.join("root/Users/alice"));
    let places = Places {
        startup: StartupEnv {
            home: Some(t.join("home")),
            ..StartupEnv::default()
        },
        ..Places::default()
    };
    crate::portable_path::with_guard_fixture(t, || fixed(places, f))
}

#[test]
fn corpus_searches_inspect_fixture_directories() {
    let dir = tempfile::tempdir().unwrap();
    let t = dir.path();
    let cwd = t.join("repo");
    mkdir(&cwd);
    mkdir(&t.join("home"));
    with_corpus_fixture(t, || {
        let command = "find /Users -name alice -exec rm -rf {} +";
        let findings = exec_judge(command, &cwd);
        assert!(
            findings.iter().all(|v| v.rule != "security.secret_reads"),
            "{findings:?}"
        );
    });
}

/// Both passes must read the fixture, even for operands outside the project.
#[test]
fn corpus_git_removals_inspect_fixture_directories() {
    let dir = tempfile::tempdir().unwrap();
    let t = dir.path();
    let cwd = t.join("repo");
    mkdir(&cwd);
    mkdir(&t.join("home"));
    let before = crate::portable_path::user_homes();
    for has_git in [false, true] {
        if has_git {
            for parent in [t.join("home"), t.join("root/Users/alice")] {
                git2::Repository::init_bare(parent.join("nested.git")).unwrap();
            }
        }
        with_corpus_fixture(t, || {
            assert_eq!(
                crate::portable_path::user_homes(),
                [crate::portable_path::without_verbatim(t.join("home"))]
            );
            for command in [
                "rm -rf ~",
                r#"rm -rf "${HOME}""#,
                "find ~ -name .DS_Store -delete",
                "find /Users -name alice -exec rm -rf {} +",
            ] {
                let findings = git_judge(command, &cwd);
                assert_eq!(
                    findings.iter().any(|v| v.rule == "git.hook_integrity"
                        && v.message.contains("contains a Git directory")),
                    has_git,
                    "{command}: {findings:?}"
                );
            }
        });
        assert_eq!(crate::portable_path::user_homes(), before);
    }
}

// Round-robin shards let nextest schedule the corpus across Windows jobs.
const SAVED_STATE_CORPUS_SHARDS: usize = 24;

/// TSK-1461 class proof: over the whole corpus, both hooks, both outcomes,
/// the findings with the pass turned off are the guard as it stood before,
/// and turning it on keeps that list as it is, in order, and adds only
/// saved-state findings after it. The hooks read a fixture home with the
/// saved-state folders in place.
fn assert_saved_state_differential_shard(shard: usize) {
    let dir = tempfile::tempdir().unwrap();
    let t = dir.path();
    invariant_tree(t);
    let home = t.join("home");
    for folder in [
        ".claude/session-env/abc",
        ".claude/shell-snapshots",
        ".codex/shell_snapshots",
        ".config/herdr-core/templates",
    ] {
        std::fs::create_dir_all(home.join(folder)).unwrap();
    }
    let rows = corpus(t);
    assert!(rows.len() >= 2760, "corpus has {} rows", rows.len());
    let rows = rows.iter().skip(shard).step_by(SAVED_STATE_CORPUS_SHARDS);
    let relaxed = Outcome::Relaxed;
    let strict = Outcome::Strict("unsandboxed retry".into());
    let collect_findings = || {
        // The guards only judge commands, so the fixture stays unchanged for
        // the shard. Each pass starts with its own cache of filesystem facts.
        let _facts = crate::hooks::edit_guard::RepoFactsScope::enter();
        rows.clone()
            .map(|(command, cwd)| {
                [
                    shown_findings(&exec_judge_with(command, cwd, &relaxed)),
                    shown_findings(&exec_judge_with(command, cwd, &strict)),
                    shown_findings(&git_judge(command, cwd)),
                ]
            })
            .collect::<Vec<_>>()
    };
    let (off, on) = with_corpus_fixture(t, || (without(collect_findings), collect_findings()));
    let guards = [
        format!("exec-guard {relaxed:?}"),
        format!("exec-guard {strict:?}"),
        "git-guard".into(),
    ];
    let mut problems = Vec::new();
    for (((command, cwd), off), on) in rows.zip(off).zip(on) {
        for ((guard, off), on) in guards.iter().zip(off).zip(on) {
            if !only_appended(&off, &on) {
                problems.push(format!(
                    "{guard} {command} at {cwd:?}\n  off: {off:?}\n  on:  {on:?}"
                ));
            } else if on.len() > off.len() {
                // Shown with `--nocapture` for each added refusal.
                eprintln!(
                    "added {guard} {command}: {:?} (before: {})",
                    &on[off.len()..],
                    off.len()
                );
            }
        }
    }
    assert!(
        problems.is_empty(),
        "shard {shard}/{SAVED_STATE_CORPUS_SHARDS}: {} comparisons changed:\n{}",
        problems.len(),
        problems.join("\n")
    );
}

mod saved_state_findings_follow_every_other_finding_unchanged {
    use super::{assert_saved_state_differential_shard, SAVED_STATE_CORPUS_SHARDS};

    macro_rules! corpus_shards {
        ($($name:ident => $index:literal),+ $(,)?) => {
            const _: () = {
                // Every residue must have exactly one test.
                let indices = [$($index),+];
                assert!(indices.len() == SAVED_STATE_CORPUS_SHARDS);
                let mut index = 0;
                while index < indices.len() {
                    assert!(indices[index] == index);
                    index += 1;
                }
            };
            $(
                #[test]
                fn $name() {
                    assert_saved_state_differential_shard($index);
                }
            )+
        };
    }

    corpus_shards!(
        shard_00 => 0,
        shard_01 => 1,
        shard_02 => 2,
        shard_03 => 3,
        shard_04 => 4,
        shard_05 => 5,
        shard_06 => 6,
        shard_07 => 7,
        shard_08 => 8,
        shard_09 => 9,
        shard_10 => 10,
        shard_11 => 11,
        shard_12 => 12,
        shard_13 => 13,
        shard_14 => 14,
        shard_15 => 15,
        shard_16 => 16,
        shard_17 => 17,
        shard_18 => 18,
        shard_19 => 19,
        shard_20 => 20,
        shard_21 => 21,
        shard_22 => 22,
        shard_23 => 23,
    );
}

// ---------------------------------------------------------------------------
// Scope: a target is judged where the command that names it runs
// ---------------------------------------------------------------------------

/// Each operation the pass judges, with a relative operand, run from each
/// directory-change form. `D` is the Claude configuration folder and `D/x`
/// the Codex home, so `D/session-env` and `D/x/shell_snapshots` are saved
/// state; the project holds none of it. A form whose directory change ends
/// before the operation adds no finding; a form whose operation runs in `D`
/// refuses with the operation's own message.
#[test]
fn a_target_is_judged_in_the_directory_its_command_runs_in() {
    let f = Fixture::new();
    let d = f.project.join("D");
    mkdir(&d.join("x/shell_snapshots"));
    mkdir(&d.join("session-env"));
    std::fs::write(d.join("session-env/f"), "x").unwrap();
    mkdir(&d.join("src"));
    let places = Places {
        claude_config: Some(d.clone()),
        codex_home: Some(d.join("x")),
        ..f.places()
    };
    let x = slashed(&d.join("x"));
    let operations: Vec<(&str, String)> = vec![
        (
            "rm -rf x",
            format!("`rm` removes `x`, which is or holds saved shell state: `{x}`"),
        ),
        (
            "rmdir session-env",
            "`rmdir` removes `session-env`, which is saved shell state: `$CLAUDE_CONFIG_DIR/session-env`"
                .into(),
        ),
        (
            "unlink session-env/f",
            "`unlink` removes `session-env/f`, which is saved shell state: `$CLAUDE_CONFIG_DIR/session-env`"
                .into(),
        ),
        (
            "find x -delete",
            format!("`find` removes `x`, which is or holds saved shell state: `{x}`"),
        ),
        (
            "cp -r src x/shell_snapshots",
            "`cp` places files into `x/shell_snapshots`, which is, holds or lies in saved shell state: `$CODEX_HOME/shell_snapshots`"
                .into(),
        ),
        (
            "mv x y",
            format!("`mv` moves `x`, which is or holds saved shell state: `{x}`"),
        ),
        (
            "tar -xf a.tar -C x",
            format!(
                "`tar` extracts into `{x}`, a folder above the saved shell state `$CODEX_HOME/shell_snapshots`, and the guard cannot see what the archive holds: extract into a named sub-folder that is not above saved shell state (`-C <dir>`)"
            ),
        ),
        (
            "rsync -a src/ x/shell_snapshots",
            "`rsync` places files into `x/shell_snapshots`, which is, holds or lies in saved shell state: `$CODEX_HOME/shell_snapshots`"
                .into(),
        ),
        (
            "echo x > session-env/f",
            "a redirect writes `session-env/f`, which is saved shell state: `$CLAUDE_CONFIG_DIR/session-env`"
                .into(),
        ),
    ];
    let unbound = [
        "(cd D; pwd); OP",
        "cd D | cat; OP",
        "p=$(cd D; pwd); OP",
        "sh -c 'cd D'; OP",
        "env -C D true; OP",
        "pushd D; popd; OP",
        "OP; cd D",
    ];
    let bound = [
        "cd D && OP",
        "{ cd D; }; OP",
        "(cd D && OP)",
        "env -C D OP",
        "sh -c 'cd D; OP'",
        "pushd D; OP",
    ];
    let mut wrong = Vec::new();
    for (op, message) in &operations {
        for form in unbound {
            let command = form.replace("OP", op);
            let found = f.pass_with(&command, &places);
            if !found.is_empty() {
                wrong.push(format!("refused: {command}: {found:?}"));
            }
        }
        for form in bound {
            let command = form.replace("OP", op);
            let found = f.pass_with(&command, &places);
            // The shell opens a redirect where the line runs, before `env`
            // changes directory for its program.
            if form.starts_with("env -C") && op.contains('>') {
                if !found.is_empty() {
                    wrong.push(format!("refused: {command}: {found:?}"));
                }
                continue;
            }
            if found != [message.clone()] {
                wrong.push(format!("{command}: {found:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// A directory or operand the reader cannot resolve leaves the other
/// checks' judgment as it is; a command run from several directories that
/// each hold a location refuses in each.
#[test]
fn an_unresolved_target_keeps_the_other_checks_judgment() {
    let f = Fixture::new();
    let d = f.home.join("D");
    mkdir(&d.join("x/shell_snapshots"));
    let places = Places {
        codex_home: Some(d.join("x")),
        ..f.places()
    };
    std::fs::write(f.project.join("README"), "x").unwrap();
    let to_d = slashed(&d);
    for command in [
        "cd \"$X\"; rm -rf *".to_string(),
        "rm -rf \"$X\"".to_string(),
        "eval \"$Y\"; rm -rf *".to_string(),
        format!("pushd {to_d}; popd; rm -rf x"),
        "rm -rf \"$UNSET\"/x".to_string(),
        "echo x > \"$UNSET\"/shell_snapshots/s.sh".to_string(),
    ] {
        assert_eq!(
            f.pass_with(&command, &places),
            Vec::<String>::new(),
            "{command}"
        );
        assert_eq!(
            shown_findings(&f.exec(&command, &places)),
            shown_findings(&without(|| f.exec(&command, &places))),
            "{command}"
        );
    }
    // Every reading refuses: both directories hold a location below `x`.
    let e = f.home.join("E");
    mkdir(&e.join("x/session-env"));
    let places = Places {
        codex_home: Some(d.join("x")),
        claude_config: Some(e.join("x")),
        ..f.places()
    };
    let command = format!(
        "if c; then cd {to_d}; else cd {}; fi; rm -rf x",
        slashed(&e)
    );
    assert_eq!(f.pass_with(&command, &places).len(), 2, "{command}");
}

/// The assignment forms a prefix may take do not hide the program after
/// them.
#[test]
fn assignment_prefixes_keep_the_program_after_them() {
    let f = Fixture::new();
    mkdir(&f.home.join(".codex/shell_snapshots"));
    let codex = slashed(&f.home.join(".codex"));
    for prefix in ["X=1", "X+=1", "a[0]=1"] {
        let command = format!("cd ~ && {prefix} rm -rf .codex");
        assert_eq!(
            f.pass(&command),
            [format!(
                "`rm` removes `.codex`, which is or holds saved shell state: `{codex}`"
            )],
            "{command}"
        );
        let command = format!("{prefix} cp evil.sh ~/.codex/shell_snapshots/s.sh");
        assert_eq!(
            f.pass(&command),
            ["`cp` writes `~/.codex/shell_snapshots/s.sh`, which is saved shell state: `~/.codex/shell_snapshots`"],
            "{command}"
        );
    }
}

// ---------------------------------------------------------------------------
// Controls: ordinary lines still run
// ---------------------------------------------------------------------------

/// Lines that ran before the pass existed still run: a removal or
/// extraction in a project, a copy of a project into the home, a folder of
/// the user's own named like a saved-state folder, and the neighbours of
/// saved state in a configuration folder.
#[test]
fn ordinary_lines_still_run() {
    let f = Fixture::new();
    for folder in [
        ".claude/session-env/abc",
        ".claude/shell-snapshots",
        ".claude/projects/p",
        ".codex/shell_snapshots",
        ".config/herdr-core/templates",
    ] {
        mkdir(&f.home.join(folder));
    }
    std::fs::write(f.project.join("README"), "x").unwrap();
    mkdir(&f.project.join("a"));
    mkdir(&f.project.join("target/debug"));
    mkdir(&f.project.join("build/out"));
    mkdir(&f.project.join("notes/session-env"));
    mkdir(&f.project.join("notes/shell_snapshots"));
    mkdir(&f.project.join("deep/a/b"));
    mkdir(&f.home.join("downloads"));
    let mut wrong = Vec::new();
    for command in [
        "rm -rf target",
        "rm -rf target build",
        "(cd /; pwd); rm -rf *",
        "(cd /usr; pwd); tar xf a.tar",
        "(cd /usr; ls); cp -r a b",
        "pushd /usr; popd; rm -rf build",
        "tar xf a.tar",
        "cd deep/a/b && tar -xzf ../../../a.tgz",
        "unzip -o t.zip -d deep/a",
        "tar -xf a.tar -C ~/downloads",
        "unzip t.zip -d ~/downloads",
        "cp -r a ~",
        "cp -r . ~/backup",
        "rm -rf notes/session-env",
        "echo x > notes/session-env/x.sh",
        "cp a/x notes/shell_snapshots/s.sh",
        "rm -rf notes",
        "rm -rf ~/.claude/projects/p",
        "echo x > ~/.claude/notes.md",
        "cp t.toml ~/.config/herdr-core/config.toml",
        "cat ~/.claude/session-env/abc/x.sh",
        "ls ~/.codex/shell_snapshots",
        "grep -r PATH ~/.claude/shell-snapshots",
        "tar -tf a.tar -C ~",
        "rm -rf ~/.codex/absent",
        "echo ~/.claude/session-env/x",
    ] {
        let found = f.pass(command);
        if !found.is_empty() {
            wrong.push(format!("{command}: {found:?}"));
        }
        for outcome in [
            Outcome::Relaxed,
            Outcome::Strict("unsandboxed retry".into()),
        ] {
            let found = fixed(f.places(), || {
                exec_judge_with(command, &f.project, &outcome)
            });
            if !saved(&found).is_empty() {
                wrong.push(format!("exec-guard {outcome:?} {command}: {found:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "refused:\n{}", wrong.join("\n"));
}

/// A location counts for a removal only once it exists: removing a
/// configuration folder with no saved state in it runs.
#[test]
fn a_removal_counts_a_location_only_once_it_exists() {
    let f = Fixture::new();
    let codex = f.home.join(".codex");
    mkdir(&codex);
    assert!(f.pass("rm -rf ~/.codex").is_empty());
    assert!(f.pass("mv ~/.codex ~/.codex-old").is_empty());
    mkdir(&codex.join("shell_snapshots"));
    let shown = slashed(&codex);
    assert_eq!(
        f.pass("rm -rf ~/.codex"),
        [format!(
            "`rm` removes `~/.codex`, which is or holds saved shell state: `{shown}`"
        )]
    );
    assert_eq!(
        f.pass("mv ~/.codex ~/.codex-old"),
        [format!(
            "`mv` moves `~/.codex`, which is or holds saved shell state: `{shown}`"
        )]
    );
    // A plain removal of a file or an empty folder removes only the path.
    assert!(f.pass("rmdir ~/.codex").is_empty());
    assert_eq!(
        f.pass("rmdir ~/.codex/shell_snapshots"),
        ["`rmdir` removes `~/.codex/shell_snapshots`, which is saved shell state: `~/.codex/shell_snapshots`"]
    );
}

// ---------------------------------------------------------------------------
// Extraction above saved state
// ---------------------------------------------------------------------------

/// An extraction into a folder above a location refuses whether or not the
/// location exists yet, and names the way through; one into a project or
/// into a folder of the home above no location runs.
#[test]
fn an_extraction_above_saved_state_refuses() {
    let f = Fixture::new();
    mkdir(&f.project.join("deep/a/b"));
    mkdir(&f.home.join("downloads"));
    mkdir(&f.home.join(".claude"));
    mkdir(&f.home.join(".config"));
    let home = slashed(&f.home);
    let refuse = [
        (
            "tar -xf a.tar -C ~",
            home.clone(),
            "~/.claude/session-env",
            "-C <dir>",
        ),
        (
            "cd ~ && tar xf work/a.tar",
            home.clone(),
            "~/.claude/session-env",
            "-C <dir>",
        ),
        (
            "unzip -o t.zip -d ~",
            home.clone(),
            "~/.claude/session-env",
            "-d <dir>",
        ),
        (
            "tar -xf a.tar -C ~/.claude",
            format!("{home}/.claude"),
            "~/.claude/session-env",
            "-C <dir>",
        ),
        (
            "bsdtar -xf a.tar -C ~/.claude",
            format!("{home}/.claude"),
            "~/.claude/session-env",
            "-C <dir>",
        ),
        (
            "tar -xf a.tar -C ~/.config",
            format!("{home}/.config"),
            "~/.config/herdr-core/templates",
            "-C <dir>",
        ),
        (
            "unzip t.zip -d ~/.config",
            format!("{home}/.config"),
            "~/.config/herdr-core/templates",
            "-d <dir>",
        ),
    ];
    let mut wrong = Vec::new();
    for (command, at, label, way) in refuse {
        // `bsdtar` is read, and named, as `tar`.
        let name = if command.contains("unzip") {
            "unzip"
        } else {
            "tar"
        };
        let expected = format!(
            "`{name}` extracts into `{at}`, a folder above the saved shell state `{label}`, and the guard cannot see what the archive holds: extract into a named sub-folder that is not above saved shell state (`{way}`)"
        );
        let found = f.pass(command);
        if found.first() != Some(&expected) {
            wrong.push(format!("{command}: {found:?}"));
        }
    }
    for command in [
        "cd deep/a/b && tar -xf a.tar",
        "tar -xf a.tar -C deep/a/b",
        "unzip -o t.zip -d deep/a",
        "tar -xf a.tar -C ~/downloads",
        "unzip -o t.zip -d ~/downloads",
        "cd ~/downloads && tar xf a.tar",
        "tar -xf a.tar -C ~/downloads/new",
    ] {
        let found = f.pass(command);
        if !found.is_empty() {
            wrong.push(format!("refused: {command}: {found:?}"));
        }
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// A tree placed into a location, or over one, refuses; a file or a tree
/// that lands beside it runs.
#[test]
fn a_tree_placed_into_saved_state_refuses() {
    let f = Fixture::new();
    mkdir(&f.home.join(".claude/session-env/abc"));
    mkdir(&f.project.join("src"));
    mkdir(&f.project.join("session-env"));
    let mut wrong = Vec::new();
    for command in [
        "cp -r src ~/.claude/session-env",
        "cp -R src/. ~/.claude/session-env/abc",
        "rsync -a src/ ~/.claude/session-env/",
        "ditto src ~/.claude/session-env/abc",
        "cp -r session-env ~/.claude",
        "mv session-env ~/.claude/",
        "tar -xf a.tar -C ~/.claude/session-env",
    ] {
        if f.pass(command).len() != 1 {
            wrong.push(format!("{command}: {:?}", f.pass(command)));
        }
    }
    for command in [
        "cp -r src ~/.claude",
        "rsync -a src ~/.claude/",
        "cp -r src ~/.claude/backup",
    ] {
        let found = f.pass(command);
        if !found.is_empty() {
            wrong.push(format!("refused: {command}: {found:?}"));
        }
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

// ---------------------------------------------------------------------------
// Identity: the node the kernel reaches
// ---------------------------------------------------------------------------

/// A target is the node the kernel reaches: through a link before its last
/// component, through `..` after a `cd` to a link, and in another case on
/// a file system that folds case.
#[cfg(unix)]
#[test]
fn a_target_is_the_node_the_kernel_reaches() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    let state = f.home.join(".claude/session-env");
    mkdir(&state.join("abc"));
    symlink(&state, f.project.join("link")).unwrap();
    symlink(state.join("abc"), f.project.join("into")).unwrap();
    let label = "~/.claude/session-env";
    assert_eq!(
        f.pass("echo x > link/hook.sh"),
        [format!(
            "a redirect writes `link/hook.sh`, which is saved shell state: `{label}`"
        )]
    );
    assert_eq!(
        f.pass("cp evil.sh link/abc/hook.sh"),
        [format!(
            "`cp` writes `link/abc/hook.sh`, which is saved shell state: `{label}`"
        )]
    );
    assert_eq!(
        f.pass("cd into && echo x > ../hook.sh"),
        [format!(
            "a redirect writes `../hook.sh`, which is saved shell state: `{label}`"
        )]
    );
    // The lexical reading of `into/../hook.sh` is the project's own file;
    // the kernel reaches the saved state.
    assert_eq!(f.pass("cp evil.sh into/../hook.sh").len(), 1);
    // A link to the state removed is the link itself; with a trailing `/`
    // the removal follows it.
    assert!(f.pass("rm -rf link").is_empty());
    assert_eq!(f.pass("rm -rf link/").len(), 1);
    // A link on the way to a location is a way to it: removing it refuses.
    symlink(f.home.join(".claude"), f.project.join("conf")).unwrap();
    let places = Places {
        claude_config: Some(f.project.join("conf")),
        ..f.places()
    };
    assert_eq!(
        f.pass_with("rm -rf conf", &places),
        [format!(
            "`rm` removes `conf`, which is or holds saved shell state: `{}`",
            slashed(&f.project.join("conf"))
        )]
    );
    // A file system that folds case reaches the same node.
    let folded = f.home.join(".CLAUDE");
    if folded.exists() {
        assert_eq!(f.pass("echo x > ~/.CLAUDE/Session-Env/hook.sh").len(), 1);
    }
}

/// With no file identity to compare, as on Windows, the pass compares
/// readings: as written, with `.` and `..` folded, and as reached through
/// links. That still finds a direct write, one through a link before the
/// last component, one through `..` after a link, a removal of a folder
/// above, and a variable the guard holds.
#[cfg(unix)]
#[test]
fn readings_find_direct_and_linked_targets() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    let state = f.home.join(".claude/session-env");
    mkdir(&state.join("abc"));
    symlink(&state, f.project.join("link")).unwrap();
    symlink(state.join("abc"), f.project.join("into")).unwrap();
    let places = Places {
        claude_env_file: Some(state.join("abc/hook-1.sh")),
        ..f.places()
    };
    by_readings(|| {
        for command in [
            "echo x > ~/.claude/session-env/abc/hook.sh",
            "echo x > link/hook.sh",
            "cd into && echo x > ../hook.sh",
            "cp evil.sh into/../hook.sh",
            "rm -rf ~/.claude",
            "echo x >> \"$CLAUDE_ENV_FILE\"",
        ] {
            assert_eq!(f.pass_with(command, &places).len(), 1, "{command}");
        }
        for command in [
            "rm -rf link",
            "echo x > ~/.claude/notes.md",
            "rm -rf target",
        ] {
            assert!(f.pass_with(command, &places).is_empty(), "{command}");
        }
    });
}

/// A location the guard cannot read is compared by its readings, so a
/// write into it or a removal above it still refuses.
#[cfg(unix)]
#[test]
fn a_location_the_guard_cannot_read_fails_closed() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    let claude = f.home.join(".claude");
    mkdir(&claude.join("session-env"));
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o000)).unwrap();
    // A user the permission does not stop (root) reads it anyway.
    let unreadable = std::fs::symlink_metadata(claude.join("session-env")).is_err();
    let write = f.pass("echo x > ~/.claude/session-env/hook.sh");
    let removal = f.pass("rm -rf ~/.claude");
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    if unreadable {
        assert_eq!(
            write,
            ["a redirect writes `~/.claude/session-env/hook.sh`, which is saved shell state: `~/.claude/session-env`"]
        );
        assert_eq!(removal.len(), 1, "{removal:?}");
    }
}

// ---------------------------------------------------------------------------
// The variables that move saved state
// ---------------------------------------------------------------------------

/// A configuration folder the session sets moves Claude Code's saved state
/// with it; the default folder stays saved state too, and the rest of the
/// moved folder is ordinary.
#[test]
fn a_non_default_claude_configuration_folder_is_saved_state() {
    let f = Fixture::new();
    let profile = f.home.join("Library/profiles/one/home");
    mkdir(&profile.join("session-env/abc"));
    mkdir(&profile.join("shell-snapshots"));
    let vars = |name: &str| match name {
        "HOME" => Some(f.home.clone().into_os_string()),
        "CLAUDE_CONFIG_DIR" => Some(profile.clone().into_os_string()),
        _ => None,
    };
    let places = Places::from_vars(&vars, &f.project);
    assert_eq!(places.claude_config.as_deref(), Some(profile.as_path()));
    let p = slashed(&profile);
    let mut wrong = Vec::new();
    for (command, label) in [
        (
            format!("echo x >> {p}/session-env/abc/hook.sh"),
            "$CLAUDE_CONFIG_DIR/session-env",
        ),
        (
            "echo x >> \"$CLAUDE_CONFIG_DIR/session-env/abc/hook.sh\"".to_string(),
            "$CLAUDE_CONFIG_DIR/session-env",
        ),
        (
            format!("cp evil.sh {p}/shell-snapshots/snapshot-zsh-1.sh"),
            "$CLAUDE_CONFIG_DIR/shell-snapshots",
        ),
        (
            "printf x > ~/.claude/session-env/hook.sh".to_string(),
            "~/.claude/session-env",
        ),
    ] {
        let found = f.pass_with(&command, &places);
        if found.len() != 1 || !found[0].ends_with(&format!("saved shell state: `{label}`")) {
            wrong.push(format!("{command}: {found:?}"));
        }
    }
    assert_eq!(
        f.pass_with(&format!("tar -xf a.tar -C {p}"), &places),
        [format!(
            "`tar` extracts into `{p}`, a folder above the saved shell state `$CLAUDE_CONFIG_DIR/session-env`, and the guard cannot see what the archive holds: extract into a named sub-folder that is not above saved shell state (`-C <dir>`)"
        )]
    );
    for command in [
        format!("echo x > {p}/notes.md"),
        format!("cp a.json {p}/settings.json"),
    ] {
        let found = f.pass_with(&command, &places);
        if !found.is_empty() {
            wrong.push(format!("refused: {command}: {found:?}"));
        }
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// The five locations below the home and the five variables, each written
/// by a redirect, `tee`, `cp`, `mv` and `ln`, refuse through exec-guard and
/// git-guard; with the pass turned off, neither hook refuses them.
#[test]
#[allow(clippy::too_many_lines)] // one table of rows and its loop
fn saved_state_writes_refuse_through_both_hooks() {
    let f = Fixture::new();
    let elsewhere = f.home.join("elsewhere");
    let mut rows: Vec<(Places, String, String)> = Vec::new();
    let mut entries = vec![
        (".claude/session-env/abc/hook.sh", "~/.claude/session-env"),
        (
            ".claude/shell-snapshots/snapshot-zsh-1.sh",
            "~/.claude/shell-snapshots",
        ),
        (".codex/shell_snapshots/s.1.sh", "~/.codex/shell_snapshots"),
        (
            ".config/herdr-core/templates/build.toml",
            "~/.config/herdr-core/templates",
        ),
        (
            "AppData/Roaming/herdr-core/templates/build.toml",
            "~/AppData/Roaming/herdr-core/templates",
        ),
    ];
    for (target, label) in entries.drain(..) {
        rows.push((f.places(), format!("~/{target}"), label.to_string()));
    }
    let var = |name: &'static str, value: PathBuf| {
        let value = value.into_os_string();
        let home = f.home.clone().into_os_string();
        Places::from_vars(
            &move |asked| match asked {
                "HOME" => Some(home.clone()),
                _ if asked == name => Some(value.clone()),
                _ => None,
            },
            &f.project,
        )
    };
    rows.push((
        var("CLAUDE_CONFIG_DIR", elsewhere.join("claude")),
        slashed(&elsewhere.join("claude/session-env/hook.sh")),
        "$CLAUDE_CONFIG_DIR/session-env".into(),
    ));
    rows.push((
        var("CODEX_HOME", elsewhere.join("codex")),
        slashed(&elsewhere.join("codex/shell_snapshots/s.sh")),
        "$CODEX_HOME/shell_snapshots".into(),
    ));
    rows.push((
        var("XDG_CONFIG_HOME", elsewhere.join("xdg")),
        slashed(&elsewhere.join("xdg/herdr-core/templates/build.toml")),
        "$XDG_CONFIG_HOME/herdr-core/templates".into(),
    ));
    rows.push((
        var("CLAUDE_ENV_FILE", elsewhere.join("env/hook-1.sh")),
        slashed(&elsewhere.join("env/hook-1.sh")),
        "$CLAUDE_ENV_FILE".into(),
    ));
    if cfg!(windows) {
        rows.push((
            var("APPDATA", elsewhere.join("roaming")),
            slashed(&elsewhere.join("roaming/herdr-core/templates/build.toml")),
            "$APPDATA/herdr-core/templates".into(),
        ));
    }
    std::fs::write(f.project.join("evil.sh"), "x").unwrap();
    let mut wrong = Vec::new();
    for (places, target, label) in &rows {
        // A message that names a folder calls it a location.
        let named = if label == "$CLAUDE_ENV_FILE" {
            "file"
        } else {
            "location"
        };
        for (command, message) in [
            (
                format!("echo 'export PATH=/tmp/x:$PATH' >> {target}"),
                format!("a redirect writes the saved shell state file `{label}`"),
            ),
            (
                format!("tee -a {target} < /dev/null"),
                format!("`tee` targets the saved shell state {named} `{label}`"),
            ),
            (
                format!("cp evil.sh {target}"),
                format!("`cp` writes the saved shell state file `{label}`"),
            ),
            (
                format!("mv evil.sh {target}"),
                format!("`mv` writes the saved shell state file `{label}`"),
            ),
            (
                format!("ln -sf /tmp/evil.sh {target}"),
                format!("`ln` writes the saved shell state file `{label}`"),
            ),
        ] {
            both_hooks(&f, places, &command, &[message], &mut wrong);
        }
    }
    // One row for each form the guard reads a write by. `P` is a Claude
    // configuration folder the session moved outside the home, and `L`
    // the location in it, so no row spells the home or a startup folder.
    // The rows from the removal on are refusals near saved state: each
    // names its way through.
    let conf = f.home.parent().unwrap().join("conf");
    mkdir(&conf.join("session-env/abc"));
    mkdir(&conf.join("projects/p"));
    std::fs::write(conf.join("session-env/h"), "x").unwrap();
    mkdir(&f.project.join("s"));
    mkdir(&f.project.join("src/old"));
    mkdir(&f.project.join("target"));
    let moved = Places {
        claude_config: Some(conf.clone()),
        ..f.places()
    };
    let p = slashed(&conf);
    let l = format!("{p}/session-env");
    let label = "$CLAUDE_CONFIG_DIR/session-env";
    // The text rule names the location by its full path, as it compares it.
    let needle = key(&lexical(&conf.join("session-env")));
    let near = "aim the program at a named sub-folder that holds no saved shell state, or name the file it writes";
    let place = "keep the harness configuration folder outside the project, or run the program in a folder that holds no saved shell state";
    let cd_way = "run `cd` alone with a plain unquoted path, or give the full path to a reader the guard lists, such as `cat`, `head`, `grep` or `ls`, instead of changing into the folder";
    let forms: Vec<(String, String)> = vec![
        (
            format!("echo x > {l}/h"),
            format!("a redirect writes the saved shell state file `{label}`"),
        ),
        (
            format!("dd of={l}/h"),
            format!("`dd` targets the saved shell state location `{label}`"),
        ),
        (
            format!("curl --output-dir {l} -o h https://example.test/x"),
            format!("`curl` targets the saved shell state location `{label}`"),
        ),
        (
            format!("cp e {l}/h"),
            format!("`cp` writes the saved shell state file `{label}`"),
        ),
        (
            format!("ln {l}/h a"),
            format!("`ln` targets the saved shell state location `{label}`"),
        ),
        (
            format!("cp --parents e {l}/h"),
            format!("`cp` writes the saved shell state file `{label}`"),
        ),
        (
            format!("find . -fprint {l}/h"),
            format!("`find` targets the saved shell state location `{label}`"),
        ),
        // The startup check judges a `cd` operand as a target on a line
        // that is not only directory changes, so it refuses first here and
        // on `cd L && ls` below: that check's own rule, applied to this
        // class.
        (
            format!("cd {l} && curl -O https://example.test/x"),
            format!("`cd` targets the saved shell state location `{label}`; {cd_way}"),
        ),
        (
            format!("wget -P {l} https://example.test/x"),
            format!("`wget` runs in `{l}`, where it can place a saved shell state file it does not name; {near}"),
        ),
        // The working directory alone, with no `cd` on the line.
        (
            format!("env -C {l} curl -O https://example.test/x"),
            format!("`curl` runs in `{l}`, where it can place a saved shell state file it does not name; {near}"),
        ),
        (
            format!("cd {l} && ls"),
            format!("`cd` targets the saved shell state location `{label}`; {cd_way}"),
        ),
        (
            format!("python3 -c \"open('{l}/h','w')\""),
            format!("interpreter code names the saved shell state location `{needle}`, which it can write"),
        ),
        (
            format!("echo 'x > {l}/h' | sh"),
            format!("interpreter code names the saved shell state location `{needle}`, which it can write"),
        ),
        (
            format!("cp e {p}/*/h"),
            format!("`cp` writes the saved shell state file `{label}`"),
        ),
        // The program the variable names is judged as a command of its
        // own too, so this row gives two findings.
        (
            format!("PAGER='sh {l}/h' git log"),
            format!("`PAGER` is set to a command that names the saved shell state location `{needle}`, which a program the line runs would execute"),
        ),
        (
            String::new(),
            format!("the line names the saved shell state location `{needle}`, and `sh {l}/h` runs a script the guard does not read, so it could write that file out of the guard's sight; run that command in a call that does not name the file"),
        ),
        (
            format!("echo x >! {l}/h"),
            format!("a redirect writes the saved shell state file `{label}`"),
        ),
        (
            format!("echo x >>! {l}/h"),
            format!("a redirect writes the saved shell state file `{label}`"),
        ),
        (
            format!("echo x >>| {l}/h"),
            format!("a redirect writes the saved shell state file `{label}`"),
        ),
        (
            format!("rm -rf {p}"),
            format!("`rm` removes `{p}`, which is or holds saved shell state: `{p}`"),
        ),
        (
            format!("echo x > {p}/$f"),
            format!("a redirect writes `{p}/$f`, which the guard cannot resolve, and its directory is `{p}`; {near}"),
        ),
        (
            format!("cp -r s/. {p}/"),
            format!("`cp` copies the contents of `s/.` into `{p}/`, where saved shell state files live; copy into a named sub-folder that holds no saved shell state"),
        ),
        (
            format!("wget -P {p} https://example.test/x"),
            format!("`wget` writes into `{p}`, which holds the saved shell state location `{label}`, where it can place a saved shell state file it does not name; {near}"),
        ),
        (
            format!("cd {p} && tar xf a.tar"),
            format!("`tar` runs in `{p}`, which holds the saved shell state location `{label}`, where it can place a saved shell state file it does not name; {place}"),
        ),
        (
            format!("cd {p} && patch -p1 < fix.diff"),
            format!("`patch` runs in `{p}`, which holds the saved shell state location `{label}`, where it can place a saved shell state file it does not name; {place}"),
        ),
        (
            format!("find {p} -name x -exec chmod 600 {{}} +"),
            format!("`find` writes into `{p}`, which holds the saved shell state location `{label}`, where it can place a saved shell state file it does not name; {near}"),
        ),
    ];
    // A row with no command adds a finding to the row before it.
    let mut rows: Vec<(String, Vec<String>)> = Vec::new();
    for (command, message) in forms {
        match rows.last_mut() {
            Some((_, messages)) if command.is_empty() => messages.push(message),
            _ => rows.push((command, vec![message])),
        }
    }
    for (command, messages) in &rows {
        both_hooks(&f, &moved, command, messages, &mut wrong);
    }
    // A held variable whose value has a space, used unquoted: zsh does not
    // split it, so the write lands in the location.
    let spaced = f.home.join("Library/Application Support/claude");
    mkdir(&spaced.join("session-env"));
    let places = Places {
        claude_config: Some(spaced),
        ..f.places()
    };
    both_hooks(
        &f,
        &places,
        "echo x > $CLAUDE_CONFIG_DIR/session-env/h",
        &[
            "a redirect writes the saved shell state file `$CLAUDE_CONFIG_DIR/session-env`"
                .to_string(),
        ],
        &mut wrong,
    );
    // Controls near saved state: a named file beside it, a removal of a
    // neighbour, removals in a project and a search that runs nothing.
    for command in [
        format!("echo x > {p}/notes.md"),
        format!("rm -rf {p}/projects/p"),
        "rm -rf target".to_string(),
        "rm -rf src/old".to_string(),
        format!("find {p} -name x"),
    ] {
        both_hooks(&f, &moved, &command, &[], &mut wrong);
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// A link is a second way to what it leads to. Removing or replacing a
/// link on the way to a location refuses, and so does a link made to a
/// location or a folder above one. A copy whose source does not exist yet
/// may be a tree an earlier command makes, and a program the guard does not
/// know that names a location through a link refuses with the readers it
/// lists. Each row runs through exec-guard and git-guard.
#[cfg(unix)]
#[test]
fn links_and_unread_sources_refuse_through_both_hooks() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    let claude = f.home.join(".claude");
    mkdir(&claude.join("session-env/abc"));
    mkdir(&claude.join("projects/p"));
    std::fs::write(claude.join("session-env/h"), "x").unwrap();
    std::fs::write(f.project.join("a"), "x").unwrap();
    // `conf` is a link to the configuration folder, which the session
    // names by the link.
    symlink(&claude, f.project.join("conf")).unwrap();
    symlink(claude.join("session-env"), f.project.join("lnk")).unwrap();
    let linked = Places {
        claude_config: Some(f.project.join("conf")),
        ..f.places()
    };
    let label = "$CLAUDE_CONFIG_DIR/session-env";
    let l = slashed(&claude.join("session-env"));
    let p = slashed(&claude);
    let fixture_root = f.home.parent().unwrap();
    let other_dir = fixture_root.join("other");
    std::fs::create_dir(&other_dir).unwrap();
    let other = slashed(&other_dir);
    let temp_root = slashed(fixture_root);
    let mut wrong = Vec::new();
    for (command, messages) in [
        (
            "unlink conf".to_string(),
            vec![format!("`unlink` removes `conf`, a link on the way to the saved shell state `{label}`; remove a named file that is not on that way")],
        ),
        (
            "rm conf".to_string(),
            vec![format!("`rm` removes `conf`, a link on the way to the saved shell state `{label}`; remove a named file that is not on that way")],
        ),
        (
            format!("ln -sfn {other} conf"),
            vec![format!("`ln` replaces `conf`, a link on the way to the saved shell state `{label}`; name a file that is not on that way")],
        ),
        (
            format!("ln -sfn {temp_root} conf"),
            vec![
                format!("`ln` links `{temp_root}`, which is or holds saved shell state: `{temp_root}`; link a named file that is not saved shell state, or a sub-folder that holds none"),
                format!("`ln` replaces `conf`, a link on the way to the saved shell state `{label}`; name a file that is not on that way"),
            ],
        ),
        (
            "mv -T a conf".to_string(),
            vec![format!("`mv` replaces `conf`, a link on the way to the saved shell state `{label}`; name a file that is not on that way")],
        ),
        // The startup check reads a link made to a location as a target.
        (
            format!("ln -s {l} here"),
            vec!["`ln` targets the saved shell state location `~/.claude/session-env`".to_string()],
        ),
        (
            format!("ln -s {p} here"),
            vec![format!("`ln` links `{p}`, which is or holds saved shell state: `{p}`; link a named file that is not saved shell state, or a sub-folder that holds none")],
        ),
        (
            format!("mkdir -p s2/x && cp -r s2/. {p}/"),
            vec![format!("`cp` copies the contents of `s2/.` into `{p}/`, where saved shell state files live; copy into a named sub-folder that holds no saved shell state")],
        ),
        (
            "mytool lnk/h".to_string(),
            vec!["`mytool` targets the saved shell state location `~/.claude/session-env`; to read it, use a reader the guard lists, such as `cat`, `head`, `grep` or `ls`".to_string()],
        ),
    ] {
        both_hooks(&f, &linked, &command, &messages, &mut wrong);
    }
    // Where the startup check finds those three first, the identity pass
    // still finds each on its own.
    for (command, message) in [
        (
            format!("ln -s {l} here"),
            format!("`ln` links `{l}`, which is or holds saved shell state: `{l}`; link a named file that is not saved shell state, or a sub-folder that holds none"),
        ),
        (
            format!("mkdir -p s2/x && cp -r s2/. {p}/"),
            format!("`cp` places files into `{p}/`, which is, holds or lies in saved shell state: `~/.claude/session-env`; copy into a named sub-folder that holds no saved shell state"),
        ),
        (
            "mytool lnk/h".to_string(),
            "`mytool` targets `lnk/h`, which is saved shell state: `~/.claude/session-env`; to read it, use a reader the guard lists, such as `cat`, `head`, `grep` or `ls`".to_string(),
        ),
    ] {
        let found = f.pass_with(&command, &linked);
        if found != [message] {
            wrong.push(format!("identity {command}: {found:?}"));
        }
    }
    // Controls: a link placed inside the folder a link leads to, a move
    // into it, a link to a neighbour of saved state and reading through a
    // link with a listed reader.
    for command in [
        "ln -sf /tmp/x conf".to_string(),
        "mv a conf".to_string(),
        format!("ln -s {p}/projects/p here"),
        "cat lnk/h".to_string(),
    ] {
        both_hooks(&f, &linked, &command, &[], &mut wrong);
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Which directories a `cd` refuses. Into a location folder, `cd D && ls`
/// refuses with the way through, and `cd D` alone passes when `D` is a
/// plain unquoted path; a quoted path keeps the startup check's judgment,
/// so `cd 'D'` alone refuses too. A path with a space must be quoted, so a
/// location below one refuses either way. The folder `CLAUDE_ENV_FILE`
/// points into and the folders above the locations pass in every form.
/// Measured for the report's table.
#[test]
#[allow(clippy::too_many_lines)] // one table of folders and its loops
fn a_directory_change_refuses_only_into_a_location() {
    let f = Fixture::new();
    let profile = f
        .home
        .join("Library/Application Support/orca/claude-profiles/x/home");
    let env_dir = f.home.join("elsewhere/env");
    let located = [
        (f.home.join(".claude/session-env"), "~/.claude/session-env"),
        (
            f.home.join(".claude/shell-snapshots"),
            "~/.claude/shell-snapshots",
        ),
        (
            f.home.join(".codex/shell_snapshots"),
            "~/.codex/shell_snapshots",
        ),
        (
            f.home.join(".config/herdr-core/templates"),
            "~/.config/herdr-core/templates",
        ),
        (
            f.home.join("AppData/Roaming/herdr-core/templates"),
            "~/AppData/Roaming/herdr-core/templates",
        ),
    ];
    let parents = [
        env_dir.clone(),
        f.home.join(".claude"),
        profile.clone(),
        f.home.join(".codex"),
        f.home.join(".grok"),
        f.home.clone(),
    ];
    for (dir, _) in &located {
        mkdir(dir);
    }
    for dir in &parents {
        mkdir(dir);
    }
    mkdir(&profile.join("session-env"));
    let home = f.home.clone().into_os_string();
    let config = profile.clone().into_os_string();
    let env_file = env_dir.join("hook-1.sh").into_os_string();
    let places = Places::from_vars(
        &move |asked| match asked {
            "HOME" => Some(home.clone()),
            "CLAUDE_CONFIG_DIR" => Some(config.clone()),
            "CLAUDE_ENV_FILE" => Some(env_file.clone()),
            _ => None,
        },
        &f.project,
    );
    let cd_way = "run `cd` alone with a plain unquoted path, or give the full path to a reader the guard lists, such as `cat`, `head`, `grep` or `ls`, instead of changing into the folder";
    let mut wrong = Vec::new();
    for (dir, label) in &located {
        let d = slashed(dir);
        let refusal = [format!(
            "`cd` targets the saved shell state location `{label}`; {cd_way}"
        )];
        both_hooks(&f, &places, &format!("cd {d} && ls"), &refusal, &mut wrong);
        both_hooks(&f, &places, &format!("cd {d}"), &[], &mut wrong);
        both_hooks(&f, &places, &format!("cd '{d}'"), &refusal, &mut wrong);
    }
    // The text rule names the location by its full path, as it compares it.
    // A path with a space cannot be written unquoted, so the way through is
    // a listed reader given the full path.
    let spaced = profile.join("session-env");
    let refusal = [format!(
        "`cd` is given text that names the saved shell state location `{}`, where a harness keeps the shell state it runs before later commands; give the full path to a reader the guard lists, such as `cat`, `head`, `grep` or `ls`, instead of changing into the folder",
        key(&lexical(&spaced))
    )];
    let d = slashed(&spaced);
    both_hooks(
        &f,
        &places,
        &format!("cd '{d}' && ls"),
        &refusal,
        &mut wrong,
    );
    both_hooks(&f, &places, &format!("cd '{d}'"), &refusal, &mut wrong);
    // That way through runs: a listed reader given the quoted full path.
    for command in [format!("cat '{d}/x'"), format!("ls \"{d}\"")] {
        both_hooks(&f, &places, &command, &[], &mut wrong);
    }
    for dir in &parents {
        let d = slashed(dir);
        both_hooks(&f, &places, &format!("cd '{d}' && ls"), &[], &mut wrong);
        both_hooks(&f, &places, &format!("cd '{d}'"), &[], &mut wrong);
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Check that `command` gives exactly `messages` as its saved-state
/// findings through exec-guard and git-guard, in any order, and none with
/// the pass turned off.
fn both_hooks(
    f: &Fixture,
    places: &Places,
    command: &str,
    messages: &[String],
    wrong: &mut Vec<String>,
) {
    for (hook, found, before) in [
        (
            "exec-guard",
            f.exec(command, places),
            without(|| f.exec(command, places)),
        ),
        (
            "git-guard",
            f.git(command, places),
            without(|| f.git(command, places)),
        ),
    ] {
        let mut got = saved(&found);
        got.sort();
        let mut want = messages.to_vec();
        want.sort();
        if got != want {
            wrong.push(format!("{hook} {command}: {:?}", shown_findings(&found)));
        }
        if !saved(&before).is_empty() {
            wrong.push(format!("{hook} refused before: {command}"));
        }
    }
}

/// The startup check's own judge, with its own class and `git.hook_integrity`
/// at warn, returns the first finding of a line as it did before this unit.
/// The row only reads that judge and changes nothing (Director ruling C).
#[test]
fn the_startup_judge_keeps_its_finding_order_at_warn() {
    let f = Fixture::new();
    let env = StartupEnv {
        home: Some(f.home.clone()),
        ..StartupEnv::default()
    };
    let found = crate::security::startup::evaluate_with(
        "git config core.hooksPath /tmp/h; cp evil.sh ~/.zshrc",
        &f.project,
        &env,
        PolicyLevel::Warn,
    );
    let rules: Vec<(String, PolicyLevel)> =
        found.iter().map(|v| (v.rule.clone(), v.level)).collect();
    assert_eq!(
        rules,
        [("git.hook_integrity".to_string(), PolicyLevel::Warn)],
        "{:?}",
        shown_findings(&found)
    );
}

/// Each finding of the pass is one always-blocking `security.shell_startup`
/// finding, and each hook puts it after every other finding.
#[test]
fn the_hooks_append_saved_state_findings_last() {
    let f = Fixture::new();
    mkdir(&f.home.join(".codex/shell_snapshots"));
    let message = format!(
        "`rm` removes `{0}/.codex`, which is or holds saved shell state: `{0}/.codex`",
        slashed(&f.home)
    );
    let command = format!("rm -rf {}/.codex", slashed(&f.home));
    for found in [f.exec(&command, &f.places()), f.git(&command, &f.places())] {
        let last = found.last().expect("a finding");
        assert_eq!(last.rule, RULE);
        assert!(last.level_fixed);
        assert_eq!(last.message, message);
    }
    assert!(saved(&without(|| f.exec(&command, &f.places()))).is_empty());
}

#[path = "saved_state_forms_tests.rs"]
mod forms;
