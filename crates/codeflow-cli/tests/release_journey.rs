//! Journey (TSK-106 AC-9, SPC-013 R-93 and R-96).
//!
//! - An adopter project, scaffolded and then updated by the binary Cargo
//!   built, receives a managed CI file with no `CodeFlow` release job, at every
//!   tier.
//! - A project that adopted `CodeFlow`'s release calculator the way this
//!   repository does (`release.backend = "codeflow"`, `scripts/release.py`,
//!   the path-set table and a release configuration) gets a warning from its
//!   real pre-push hook when a behaviour change carries no pending entry, is
//!   never blocked by it, is blocked when the push breaks the release tree,
//!   and the pull request job's `check-pr` blocks the same change.
//!
//! The hooks `init` installs resolve `codeflow` to the built binary through
//! `PATH`; `release.py` and the path-set table are this checkout's own.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// The published baseline the adopted fixture records: the version of the
/// binary under test, whose `init` stamps the scaffold with it.
const BASE: &str = env!("CARGO_PKG_VERSION");

/// The patch release the journey prepares on top of the baseline.
fn next() -> String {
    let mut parts = BASE.split('.').map(|part| part.parse::<u64>().unwrap());
    let (major, minor, patch) = (
        parts.next().unwrap(),
        parts.next().unwrap(),
        parts.next().unwrap(),
    );
    format!("{major}.{minor}.{}", patch + 1)
}

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[path = "support/process_folders.rs"]
mod process_folders;
use process_folders::isolated_home;

fn with_env(command: &mut Command) -> &mut Command {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_codeflow"));
    let path = std::env::join_paths(exe.parent().map(Path::to_path_buf).into_iter().chain(
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
    ))
    .expect("joinable PATH");
    command
        .env("CODEFLOW_HOME", isolated_home())
        // The PR job names the binary that reads the body, as CI does after
        // building it; pre-push passes its own (TSK-147 F4).
        .env("CODEFLOW_BIN", &exe)
        .env("PATH", path)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Journey")
        .env("GIT_AUTHOR_EMAIL", "journey@example.test")
        .env("GIT_COMMITTER_NAME", "Journey")
        .env("GIT_COMMITTER_EMAIL", "journey@example.test")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("CODEFLOW_INTEGRATE_TOKEN")
        .env_remove("CODEFLOW_HUMAN_OVERRIDE")
        .env_remove("CODEFLOW_PR_BODY")
        .env_remove("CODEFLOW_PR_DRAFT")
        .env_remove("GITHUB_BASE_REF")
        .env_remove("GITHUB_HEAD_REF")
        .env_remove("GITHUB_EVENT_NAME")
}

fn codeflow(root: &Path, args: &[&str]) -> Output {
    with_env(&mut Command::new(env!("CARGO_BIN_EXE_codeflow")))
        .args(args)
        .current_dir(root)
        .output()
        .expect("codeflow runs")
}

fn run(root: &Path, program: &str, args: &[&str]) -> Output {
    with_env(&mut Command::new(program))
        .args(args)
        .current_dir(root)
        .output()
        .expect("command runs")
}

fn git(root: &Path, args: &[&str]) -> String {
    let out = run(root, "git", args);
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn ok(out: &Output, what: &str) -> String {
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        out.status.success(),
        "{what} failed:\n{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    stdout
}

fn write(root: &Path, relative: &str, text: &str) {
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn commit(root: &Path, message: &str) -> String {
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", message]);
    git(root, &["rev-parse", "HEAD"])
}

/// Record fixture history on `main` as already landed. The installed hooks
/// refuse commits on a protected branch, so only this setup, which stands
/// for merged pull requests, runs without them; every journey step on a
/// work branch runs the real hooks.
fn landed(root: &Path, message: &str) -> String {
    git(root, &["add", "-A"]);
    git(
        root,
        &[
            "-c",
            "core.hooksPath=/dev/null",
            "commit",
            "-q",
            "-m",
            message,
        ],
    );
    git(root, &["rev-parse", "HEAD"])
}

fn python_available() -> bool {
    Command::new("python3").arg("--version").output().is_ok()
}

const RELEASE_JOBS: [&str; 5] = [
    "release-impact",
    "release-state",
    "release impact",
    "scripts/release.py",
    "check-pr",
];

/// The first of [`RELEASE_JOBS`] that `workflow` carries outside the comment
/// header at the top of the file: its leading lines that start with `#` in the
/// first column or are empty. Before the first content line no value can be
/// open, so a line there can only be a comment. From that line on everything
/// is searched, comments included, since a `#` can stand inside a value or a
/// script. Lines end where YAML ends them, so a header line hides no content.
fn carried_release_job(workflow: &str) -> Option<&'static str> {
    RELEASE_JOBS.into_iter().find(|job| {
        workflow
            .split(['\n', '\r', '\u{85}', '\u{2028}', '\u{2029}'])
            .skip_while(|line| line.is_empty() || line.starts_with('#'))
            .any(|line| line.contains(job))
    })
}

#[test]
fn a_release_job_is_found_everywhere_but_in_the_comment_header() {
    for (line, job) in [
        ("  release-impact:", "release-impact"),
        ("  release-state: # the state of main", "release-state"),
        ("    name: release impact", "release impact"),
        ("    name: release impact # a comment", "release impact"),
        ("      - run: python3 scripts/release.py sync", "scripts/release.py"),
        ("        python3 scripts/release.py sync # a comment", "scripts/release.py"),
        ("          python3 \"$tool\" check-pr", "check-pr"),
        ("      - run: echo done # scripts/release.py", "scripts/release.py"),
        // The `#` is part of the script, which runs the calculator.
        (
            "      - run: |\n          path=\"\\\n          #scripts/release.py\"\n          python3 \"${path:1}\" verify-checks",
            "scripts/release.py",
        ),
        // A quoted value that goes on in the first column.
        ("      - run: \"python3\n#scripts/release.py\"", "scripts/release.py"),
    ] {
        let workflow = format!("# a comment\n\njobs:\n{line}\n");
        assert_eq!(carried_release_job(&workflow), Some(job), "{line}");
    }
    // The comment of this repository's own file, as it stands there.
    let own = "#   hand (scripts/release.py, `verify-checks`).";
    for comment in RELEASE_JOBS
        .map(|job| format!("#{job}"))
        .iter()
        .map(String::as_str)
        .chain([own])
    {
        for header in [
            format!("{comment}\nname: ci\n"),
            format!("# a comment\r\n\r\n{comment}\r\nname: ci\r\n"),
        ] {
            assert_eq!(carried_release_job(&header), None, "{header:?}");
        }
        // After the first content line it is found, in the first column too,
        // and so it is in a file without a header.
        for searched in [
            format!("# a comment\nname: ci\n{comment}\n"),
            format!("name: ci\n{comment}\n"),
            format!("name: ci\njobs:\n    {comment}\n"),
        ] {
            assert!(carried_release_job(&searched).is_some(), "{searched:?}");
        }
    }
    for job in RELEASE_JOBS {
        assert_eq!(carried_release_job(&format!("{job}: 1\n")), Some(job));
        // Each of these ends a comment for a YAML reader.
        for end in ['\r', '\u{85}', '\u{2028}', '\u{2029}'] {
            let workflow = format!("# a comment{end}name: {job}\n");
            assert_eq!(carried_release_job(&workflow), Some(job), "{workflow:?}");
        }
    }
}

/// TSK-106 AC-8 and AC-9: the managed CI file an adopter receives, on init
/// and after an update by the built binary, carries no `CodeFlow` release job,
/// and no `CodeFlow`-only release workflow is installed.
#[test]
fn an_updated_adopter_ci_file_carries_no_codeflow_release_job() {
    for tier in ["--minimal", "--standard", "--full"] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("adopter");
        std::fs::create_dir(&root).unwrap();
        ok(&codeflow(&root, &["init", "--yes", tier]), "init");
        ok(&codeflow(&root, &["update"]), "update");
        let workflows = root.join(".github/workflows");
        let ci = std::fs::read_to_string(workflows.join("codeflow-ci.yml"))
            .unwrap_or_else(|e| panic!("{tier}: managed CI file: {e}"));
        for job in RELEASE_JOBS {
            assert!(!ci.contains(job), "{tier}: managed CI carries {job}");
        }
        assert!(
            !workflows.join("codeflow-release.yml").exists(),
            "{tier}: CodeFlow's own release workflow is not scaffolded"
        );
        for entry in std::fs::read_dir(&workflows).unwrap() {
            let text = std::fs::read_to_string(entry.unwrap().path()).unwrap();
            assert!(!text.contains("scripts/release.py"), "{tier}: {text}");
        }
    }
}

/// `CodeFlow`'s own copy of the managed file keeps no release job either, so a
/// three-way update merge has none to carry, and its release jobs run from
/// the `CodeFlow`-only workflow on pull requests, main and integration lines.
#[test]
fn codeflow_release_jobs_live_outside_the_managed_ci_file() {
    let root = workspace();
    for managed in [
        ".github/workflows/codeflow-ci.yml",
        "assets/base/ci/codeflow-ci.yml",
    ] {
        let text = std::fs::read_to_string(root.join(managed)).unwrap();
        let job = carried_release_job(&text);
        assert!(job.is_none(), "{managed} carries {job:?}");
    }
    let own = std::fs::read_to_string(root.join(".github/workflows/codeflow-release.yml")).unwrap();
    for required in [
        // Permanent placement (operator ruling, 2026-11-11): no run on a
        // push to an integration line.
        "branches: [main]\n",
        "types: [opened, synchronize, reopened, edited]",
        "name: release impact",
        "python3 scripts/release.py check-pr",
        // The body is read by the codeflow built from the same checkout.
        "cargo build --release --locked -p codeflow-cli",
        "--codeflow-bin target/release/codeflow",
        "name: release state",
        "python3 scripts/release.py check-state --ref \"$GITHUB_SHA\"",
    ] {
        assert!(
            own.contains(required),
            "codeflow-release.yml lacks {required}"
        );
    }
    let manifest =
        std::fs::read_to_string(root.join("assets/base/scaffold-manifest.toml")).unwrap();
    assert!(!manifest.contains("codeflow-release.yml"));
}

/// A project that adopted the calculator the way this repository does.
struct Adopted {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

impl Adopted {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        ok(
            &codeflow(&root, &["init", "--yes", "--full"]),
            "init --full",
        );
        let project = std::fs::read_to_string(root.join(".codeflow/project.toml")).unwrap();
        let project = match project.find("[release]") {
            Some(at) => format!("{}[release]\nbackend = \"codeflow\"\n", &project[..at]),
            None => format!("{project}\n[release]\nbackend = \"codeflow\"\n"),
        };
        write(&root, ".codeflow/project.toml", &project);
        let checkout = workspace();
        for file in [
            "scripts/release.py",
            "crates/codeflow-core/src/workgraph/path_sets.toml",
        ] {
            write(
                &root,
                file,
                &std::fs::read_to_string(checkout.join(file)).unwrap(),
            );
        }
        write(
            &root,
            "Cargo.toml",
            &format!("[workspace]\nmembers = []\n\n[workspace.package]\nversion = \"{BASE}\"\n"),
        );
        let packages: String = ["codeflow-cli", "codeflow-core", "codeflow-present"]
            .iter()
            .fold(String::new(), |mut out, name| {
                let _ = write!(
                    out,
                    "[[package]]\nname = \"{name}\"\nversion = \"{BASE}\"\n"
                );
                out
            });
        write(&root, "Cargo.lock", &format!("version = 4\n\n{packages}"));
        write(
            &root,
            "CHANGELOG.md",
            &format!("# Changelog\n\n## [{BASE}] - 2026-01-01\n\n- public\n"),
        );
        let baseline = landed(&root, "chore: published baseline");
        git(&root, &["tag", &format!("v{BASE}")]);
        let tree = git(&root, &["rev-parse", "HEAD^{tree}"]);
        let snapshot = Command::new("python3")
            .args([
                "-c",
                &format!(
                    "import sys, hashlib; sys.path.insert(0, 'scripts'); import release; \
                     text = open('CHANGELOG.md').read(); \
                     print(hashlib.sha256(release.published_snapshot(text, '{BASE}').encode()).hexdigest())"
                ),
            ])
            .current_dir(&root)
            .output()
            .unwrap();
        let snapshot = String::from_utf8_lossy(&snapshot.stdout).trim().to_string();
        let config = serde_json::json!({
            "schema_version": 2,
            "release_unit": "codeflow",
            "main_branch": "main",
            "bootstrap": {
                "comparison": {"tag": format!("v{BASE}"), "commit": baseline, "tree": tree},
                "published": {
                    "changelog_sha256": snapshot,
                    "version": BASE,
                    "source_commit": baseline,
                    "release_target_commit": baseline,
                    "source_archive_sha256": "a".repeat(64),
                },
            },
            "legacy_pending_group": {"version": "9.0.0", "impact": "major", "id": "none"},
            "required_publication_checks": ["release state"],
            "watched_contract_paths": [".codeflow/**", "project-management/templates/**"],
        });
        write(
            &root,
            ".release/config.json",
            &format!("{}\n", serde_json::to_string_pretty(&config).unwrap()),
        );
        landed(&root, "chore: adopt the release calculator");
        let mut host = serde_json::json!({
            "schema_version": 1,
            "drafts_visible": false,
            "tags": {},
            "releases": [{
                "tag": format!("v{BASE}"), "draft": false, "prerelease": false, "target": baseline,
                "body": "", "assets": [{"name": "source.tar.gz", "digest": format!("sha256:{}", "a".repeat(64))}],
            }],
        });
        host["tags"][format!("v{BASE}").as_str()] = baseline.clone().into();
        write(
            &root,
            ".git/host.json",
            &serde_json::to_string(&host).unwrap(),
        );
        let remote = dir.path().join("remote.git");
        codeflow_fixture::clone(&root, ".", remote.to_str().unwrap())
            .bare()
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .run();
        git(
            &root,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        git(&root, &["fetch", "-q", "origin"]);
        // Git before 2.48 records no remote HEAD on fetch (ADR-0091).
        git(&root, &["remote", "set-head", "origin", "-a"]);
        Self { _dir: dir, root }
    }

    /// Push from the candidate's clean checkout so tree checks can run
    /// alongside the release preflight.
    fn push(&self, branch: &str, draft: Option<&Path>) -> Output {
        git(&self.root, &["switch", "-q", branch]);
        let mut command = Command::new("git");
        // No CODEFLOW_BIN: the hook passes itself to release.py, and the
        // draft below is read only if it does.
        with_env(&mut command).env_remove("CODEFLOW_BIN");
        if let Some(draft) = draft {
            command.env("CODEFLOW_PR_DRAFT", draft);
        }
        command
            .args(["push", "-q", "origin", branch])
            .current_dir(&self.root)
            .output()
            .expect("git push runs")
    }

    fn check_pr(&self, head: &str, body: &str) -> Output {
        write(&self.root, ".git/body.md", body);
        run(
            &self.root,
            "python3",
            &[
                "-B",
                "scripts/release.py",
                "check-pr",
                "--base",
                "origin/main",
                "--head",
                head,
                "--target-ref",
                "origin/main",
                "--body-file",
                ".git/body.md",
                "--host-state",
                ".git/host.json",
            ],
        )
    }
}

fn body(impact: &str) -> String {
    format!(
        "## Summary\n\nStart the tool.\n\n## Release impact\n\n- Impact: {impact}\n- Breaking: no\n\
         - Rationale: The tool is new.\n- Migration: none\n- Unit: codeflow\n- Evidence: CHANGELOG.md entry.\n"
    )
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).to_string()
}

/// TSK-279: both declaration rules are warnings in the real pre-push hook.
#[test]
fn a_pr_draft_reports_marker_floor_and_entry_equality_without_blocking() {
    if !python_available() {
        return;
    }
    let project = Adopted::new();
    let draft = project.root.join(".git/draft body.md");
    write(&project.root, ".git/draft body.md", &body("patch"));
    for (branch, marker, message) in [
        ("feat/floor", "feat: add a tool", "below marker floor minor"),
        (
            "fix/equality",
            "fix: repair the tool",
            "must equal the impact",
        ),
    ] {
        git(&project.root, &["switch", "-q", "-c", branch, "main"]);
        write(&project.root, "src/tool.rs", "pub fn tool() {}\n");
        commit(&project.root, marker);
        let pushed = project.push(branch, Some(&draft));
        let text = stderr(&pushed);
        assert!(pushed.status.success(), "{text}");
        assert!(text.contains(message), "{text}");
        assert!(text.contains("this warning never blocks"), "{text}");
    }
}

/// TSK-106 AC-4 and AC-9: a behaviour change with no pending entry warns in
/// the real pre-push hook and is never blocked by it; the pull request job
/// blocks it; a push that breaks the release tree is blocked locally.
#[test]
#[allow(clippy::too_many_lines)] // One journey, in the order a change lives it.
fn a_behaviour_change_without_an_entry_warns_locally_and_blocks_in_the_pr_job() {
    if !python_available() {
        return;
    }
    let project = Adopted::new();
    let root = &project.root;

    // A work-in-progress push of a behaviour change with no entry: a
    // warning, never a block.
    git(root, &["switch", "-q", "-c", "feat/tool"]);
    write(root, "src/tool.rs", "pub fn tool() {}\n");
    let head = commit(root, "fix: start the tool");
    let pushed = project.push("feat/tool", None);
    let text = stderr(&pushed);
    assert!(
        pushed.status.success(),
        "a missing entry never blocks:\n{text}"
    );
    assert!(text.contains("release preflight (feat/tool)"), "{text}");
    assert!(
        text.contains("behaviour paths changed (src/tool.rs)"),
        "{text}"
    );
    assert!(text.contains("not checked against the host"), "{text}");
    assert!(
        text.contains("marker floor and entry equality not checked"),
        "{text}"
    );

    // The pull request job's full check blocks the same change.
    let no_block = project.check_pr(&head, "## Summary\n\nStart the tool.\n");
    assert_eq!(no_block.status.code(), Some(2), "{}", stderr(&no_block));
    assert!(stderr(&no_block).contains("exactly one '## Release impact' section"));
    let floor = project.check_pr(&head, &body("none"));
    assert_eq!(floor.status.code(), Some(2));
    assert!(
        stderr(&floor).contains("below marker floor patch"),
        "{}",
        stderr(&floor)
    );
    let no_entry = project.check_pr(&head, &body("patch"));
    assert_eq!(no_entry.status.code(), Some(2));
    assert!(
        stderr(&no_entry).contains("must equal the impact"),
        "{}",
        stderr(&no_entry)
    );

    // A declared `Impact: none` intent in the local PR draft silences the
    // warning for a change that has no release impact.
    git(root, &["switch", "-q", "-c", "chore/internal", "main"]);
    write(root, "src/internal.rs", "pub fn internal() {}\n");
    commit(root, "chore: an internal helper");
    let draft = root.join(".git/draft.md");
    write(root, ".git/draft.md", &body("none"));
    let quiet = project.push("chore/internal", Some(&draft));
    let text = stderr(&quiet);
    assert!(quiet.status.success(), "{text}");
    assert!(!text.contains("behaviour paths changed"), "{text}");

    // A labelled pending entry in its own fragment (ADR-0082), with its
    // stamps: no warning, and the pull request job accepts it.
    git(root, &["switch", "-q", "feat/tool"]);
    let next = next();
    write(
        root,
        "changelog.d/tool.md",
        "### Fixed\n\n<!-- codeflow:release-impact patch -->\n- **Start the tool.** A new helper.\n",
    );
    for path in ["Cargo.toml", "Cargo.lock"] {
        let text = std::fs::read_to_string(root.join(path)).unwrap();
        write(
            root,
            path,
            &text.replace(
                &format!("version = \"{BASE}\""),
                &format!("version = \"{next}\""),
            ),
        );
    }
    let broken = commit(root, "docs(changelog): add the tool entry");
    // The scaffold stamps are still the baseline: this push breaks a release tree
    // its base kept valid, so the preflight blocks it.
    let blocked = project.push("feat/tool", None);
    let text = stderr(&blocked);
    assert!(
        !blocked.status.success(),
        "a broken release tree blocks:\n{text}"
    );
    assert!(text.contains("breaks the release tree"), "{text}");
    let broken_pr = project.check_pr(&broken, &body("patch"));
    assert_eq!(broken_pr.status.code(), Some(2));

    git(root, &["switch", "-q", "feat/tool"]);
    for path in [
        ".codeflow/project.toml",
        ".codeflow/manifest.json",
        "AGENTS.md",
        "CLAUDE.md",
    ] {
        let text = std::fs::read_to_string(root.join(path)).unwrap();
        let text = text
            .replace(
                &format!("scaffold_version = \"{BASE}\""),
                &format!("scaffold_version = \"{next}\""),
            )
            .replace(
                &format!("\"scaffold_version\": \"{BASE}\""),
                &format!("\"scaffold_version\": \"{next}\""),
            )
            .replace(
                &format!("scaffold={BASE} -->"),
                &format!("scaffold={next} -->"),
            );
        write(root, path, &text);
    }
    let fixed = commit(root, &format!("chore(release): stamp {next}"));
    let pushed = project.push("feat/tool", None);
    let text = stderr(&pushed);
    assert!(pushed.status.success(), "{text}");
    assert!(!text.contains("behaviour paths changed"), "{text}");
    assert!(text.contains("release tree valid"), "{text}");
    let accepted = project.check_pr(&fixed, &body("patch"));
    assert!(
        accepted.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&accepted.stdout),
        stderr(&accepted)
    );
    assert!(
        !std::fs::read_to_string(root.join("CHANGELOG.md"))
            .unwrap()
            .contains(&format!("## [{next}]")),
        "the work PR writes no section"
    );

    fragments_merge_assemble_and_publish(&project, &fixed, &next);
}

fn release_py(root: &Path, args: &[&str]) -> Output {
    let mut all = vec!["-B", "scripts/release.py"];
    all.extend_from_slice(args);
    run(root, "python3", &all)
}

fn release_notes(root: &Path, source: &str, version: &str) -> Output {
    let tag = format!("v{version}");
    release_py(
        root,
        &[
            "release-notes",
            "--ref",
            source,
            "--source",
            source,
            "--tag",
            &tag,
            "--repository",
            "o/r",
            "--output",
            ".git/notes.md",
        ],
    )
}

/// TSK-264 AC-1, AC-6 and AC-7 (ADR-0082): two pull requests that each add
/// a fragment merge without conflict and compose one section; the dispatch
/// refuses a source that holds a fragment; a reviewed `assemble` writes the
/// section with `Impact: none`, and the notes render from it.
#[allow(clippy::too_many_lines)] // One journey, in the order a release lives it.
fn fragments_merge_assemble_and_publish(project: &Adopted, work: &str, next: &str) {
    let root = &project.root;

    // The work PR lands.
    git(root, &["switch", "-q", "main"]);
    git(
        root,
        &[
            "-c",
            "core.hooksPath=/dev/null",
            "merge",
            "-q",
            "--no-ff",
            "-m",
            "Merge feat/tool",
            work,
        ],
    );
    git(
        root,
        &[
            "-c",
            "core.hooksPath=/dev/null",
            "push",
            "-q",
            "origin",
            "main",
        ],
    );
    git(root, &["fetch", "-q", "origin"]);
    let landed = git(root, &["rev-parse", "HEAD"]);

    // A fragment at the source: the dispatch's notes step refuses it.
    let refused = release_notes(root, &landed, next);
    assert_eq!(refused.status.code(), Some(2), "{}", stderr(&refused));
    assert!(
        stderr(&refused).contains("still holds changelog fragments (changelog.d/tool.md)"),
        "{}",
        stderr(&refused)
    );

    // Two pull requests each add a fragment; they merge without conflict.
    for name in ["one", "two"] {
        git(
            root,
            &["switch", "-q", "-c", &format!("fix/{name}"), "main"],
        );
        write(
            root,
            &format!("changelog.d/{name}.md"),
            &format!(
                "### Fixed\n\n<!-- codeflow:release-impact patch -->\n- **Fix {name}.** Detail.\n"
            ),
        );
        commit(root, &format!("fix: {name}"));
    }
    let tree = run(
        root,
        "git",
        &["merge-tree", "--write-tree", "fix/one", "fix/two"],
    );
    assert!(
        tree.status.success(),
        "{}",
        String::from_utf8_lossy(&tree.stdout)
    );
    git(root, &["merge", "-q", "--no-edit", "fix/one"]);
    let state = ok(
        &release_py(root, &["check-state", "--structural", "--ref", "HEAD"]),
        "check-state on the merge",
    );
    let state: serde_json::Value = serde_json::from_str(state.trim()).unwrap();
    assert_eq!(state["version"], next, "{state}");
    for (path, label) in [
        ("changelog.d/one.md", "Fix one."),
        ("changelog.d/two.md", "Fix two."),
        ("changelog.d/tool.md", "Start the tool."),
    ] {
        assert_eq!(state["fragments"][path][0], label, "{state}");
    }

    // The reviewed assemble pull request: the section, no fragments, no impact.
    git(root, &["switch", "-q", "-c", "chore/assemble", "main"]);
    let assembled = ok(
        &release_py(root, &["assemble", "--host-state", ".git/host.json"]),
        "assemble",
    );
    assert!(
        assembled.contains("\"status\": \"assembled\""),
        "{assembled}"
    );
    // `init` keeps the folder in Git with an empty `.gitkeep` (TSK-1788
    // AC-6); `assemble` removes every fragment and leaves that file.
    let left: Vec<_> = std::fs::read_dir(root.join("changelog.d"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(left, [".gitkeep"], "{left:?}");
    let keep = std::fs::read(root.join("changelog.d/.gitkeep")).unwrap();
    assert!(keep.is_empty());
    let changelog = std::fs::read_to_string(root.join("CHANGELOG.md")).unwrap();
    let section = format!(
        "## [{next}]\n\n### Fixed\n\n<!-- codeflow:release-impact patch -->\n- **Start the tool.** A new helper.\n\n## [{BASE}]"
    );
    assert!(changelog.contains(&section), "{changelog}");
    let head = commit(root, "chore(release): assemble the pending section");
    let verdict = ok(
        &project.check_pr(&head, &body("none")),
        "check-pr on assemble",
    );
    assert!(
        verdict.contains("\"added\": [], \"declared\": \"none\", \"edited\": []"),
        "{verdict}"
    );
    ok(
        &release_notes(root, &head, next),
        "release-notes after assemble",
    );
    let text = std::fs::read_to_string(root.join(".git/notes.md")).unwrap();
    assert!(
        text.contains("- **Start the tool.** A new helper."),
        "{text}"
    );
}
