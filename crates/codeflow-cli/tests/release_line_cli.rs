//! Release lines judged where each change was introduced (TSK-145, SPC-013
//! R-120). Each test builds a working repository with a bare `origin`
//! holding `main` and two verified epic lines, then judges a release branch
//! through `codeflow ci` and the pre-push hook (the same binary, the same
//! judge) and, for a prospective completion, `task status complete`. The
//! Cargo-built binary runs; the installed `codeflow` is never used.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[path = "support/process_folders.rs"]
mod process_folders;
use process_folders::isolated_home;

fn clean_env(command: &mut Command) -> &mut Command {
    command
        .env("CODEFLOW_HOME", isolated_home())
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .env_remove("CODEFLOW_PR_BODY")
        .env_remove("GITHUB_EVENT_NAME")
        .env_remove("GITHUB_HEAD_REF")
        .env_remove("GITHUB_BASE_REF")
        .env_remove("CI_MERGE_REQUEST_TARGET_BRANCH_NAME")
        .env_remove("BITBUCKET_PR_DESTINATION_BRANCH")
        .env_remove("CI_PIPELINE_SOURCE")
        .env_remove("CI_MERGE_REQUEST_IID")
        .env_remove("BITBUCKET_PR_ID")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
}

fn output(out: &std::process::Output) -> (i32, String) {
    (
        out.status.code().unwrap_or(-1),
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    )
}

/// `CodeFlow`'s own root commit. Every fixture's main starts at it, so each
/// fixture is a fork that keeps `CodeFlow`'s root, which still gets no relief
/// from a transition table (Codex round 5).
const CODEFLOW_ROOT: &str = "f461c77bd411f5512b1fbfca3928ffee775ad869";
/// That commit's one file and the rest of its object after the tree line.
const CODEFLOW_README: &str = "# CodeFlow\n\nAI-native development framework template for Claude Code.\n\n## Status\n\nPhase 1: Foundation - In Progress\n";
const CODEFLOW_ROOT_COMMIT: &str = "author sathyassn <26560960+sathyassn@users.noreply.github.com> 1770095422 -0500\ncommitter sathyassn <26560960+sathyassn@users.noreply.github.com> 1770095422 -0500\n\nchore: initial commit\n";
const LINE_A: &str = "integration/EPC-001-one";
const LINE_B: &str = "integration/EPC-002-two";
const RELEASE: &str = "integration/release-1";
const HOLDER: &str = "TSK-009";

fn epic(id: &str) -> String {
    format!(
        "---\nid: {id}\ntitle: \"outcome {id}\"\nstatus: planning\nwork_type: feat\nspecs: []\ncreated: 2026-09-26\n---\n\n# {id}: outcome\n\n## Summary\n\nAn outcome.\n\n## Acceptance Criteria\n\n- AC-1 When used, the system shall work.\n"
    )
}

const CRITERIA: &str = "- AC-1 When run, the system shall work.\n- AC-2 (journey) On a fresh project, the command shall succeed.\n";
const LOOSER: &str = "- AC-1 When run, the system shall work sometimes.\n- AC-2 (journey) On a fresh project, the command shall succeed.\n";
const STRONGER: &str = "- AC-1 When run, the system shall work on every platform.\n- AC-2 (journey) On a fresh project, the command shall succeed.\n";

/// A task record of `epic` targeting `target`, with `criteria` and a
/// Closeout; `extra` adds frontmatter lines.
fn task(
    id: &str,
    epic: Option<&str>,
    target: &str,
    status: &str,
    criteria: &str,
    closeout: &str,
    extra: &str,
) -> String {
    let owner = epic.map_or_else(
        || "epic_id: null\nstandalone_reason: \"owns release integration\"".to_string(),
        |epic| format!("epic_id: {epic}\nstandalone_reason: null"),
    );
    format!(
        "---\nid: {id}\n{owner}\nintegration_target: {target}\ntitle: \"work {id}\"\nstatus: {status}\nwork_type: feat\nspecs: []\ndepends_on: []\n{extra}created: 2026-09-26\n---\n\n# {id}: work\n\n## Description\n\nWork.\n\n## Acceptance Criteria\n\n{criteria}\n## Closeout\n\n{closeout}"
    )
}

/// A valid block for the two criteria, reviewed at `reviewed`.
fn block(reviewed: &str) -> String {
    format!(
        "```yaml\nacceptance:\n  reviewed: {reviewed}\n  review: https://example.test/pr/1#review\n  criteria:\n    AC-1: verified | cargo test | 3 passed\n    AC-2: verified | journey ran\n  journey: verified | tests/journey.rs\n  not_verified: none\n  follow_ups: none: nothing deferred\n  verdict: approved\n```\n"
    )
}

fn path(id: &str) -> String {
    format!("project-management/tasks/{id}.md")
}

/// The line each fixture task belongs to.
fn home(id: &str) -> (Option<&'static str>, &'static str) {
    match id {
        "TSK-001" | "TSK-003" => (Some("EPC-001"), LINE_A),
        "TSK-002" | "TSK-004" => (Some("EPC-002"), LINE_B),
        _ => (None, "main"),
    }
}

/// The record of `id` as the fixture writes it.
fn record(id: &str, status: &str, criteria: &str, closeout: &str) -> String {
    let (epic, target) = home(id);
    let extra = if id == HOLDER {
        "role: release-integration\n"
    } else {
        ""
    };
    task(id, epic, target, status, criteria, closeout, extra)
}

struct Fx {
    _dir: tempfile::TempDir,
    root: PathBuf,
    origin: PathBuf,
}

impl Fx {
    /// `main` holds two epics, tasks TSK-001..004 on their lines and, when
    /// `holder`, the release-integration task; both lines are cut from main
    /// and every branch is pushed to a bare `origin` whose HEAD is main.
    fn new(holder: bool) -> Self {
        Self::with_policy(holder, "")
    }

    fn with_policy(holder: bool, extra_policy: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("work");
        let origin = dir.path().join("origin.git");
        std::fs::create_dir_all(&root).unwrap();
        let fx = Self {
            _dir: dir,
            root,
            origin,
        };
        run_git(
            fx.root.parent().unwrap(),
            &["init", "-q", "--bare", "-b", "main", "origin.git"],
        );
        fx.git(&["init", "-q", "-b", "main"]);
        fx.git(&["remote", "add", "origin", fx.origin.to_str().unwrap()]);
        fx.plant_codeflow_root();
        for id in ["EPC-001", "EPC-002"] {
            fx.write(&format!("project-management/epics/{id}.md"), &epic(id));
        }
        let mut ids = vec!["TSK-001", "TSK-002", "TSK-003", "TSK-004"];
        if holder {
            ids.push(HOLDER);
        }
        for id in ids {
            fx.write(&path(id), &record(id, "todo", CRITERIA, "Pending.\n"));
        }
        fx.write(
            ".codeflow/policy.json",
            &format!(
                "{{\n  \"schema_version\": 1,\n  \"git\": {{\"product_paths\": [\"src/**\"], \"work_planning\": \"block\", \"pr_one_task\": \"block\"{extra_policy}}}\n}}\n"
            ),
        );
        fx.write("src/lib.rs", "pub fn base() {}\n");
        // Project config from before the release rule, which the lines
        // carry: the history a transition table can bridge.
        fx.write(".codeflow/project.toml", PROJECT);
        fx.commit("chore: plan the work");
        for line in [LINE_A, LINE_B] {
            fx.git(&["branch", line, "main"]);
        }
        fx.git(&["push", "-q", "origin", "main", LINE_A, LINE_B]);
        fx
    }

    /// Start main at `CodeFlow`'s own root commit, rebuilt byte for byte, as a
    /// fork that keeps it would.
    fn plant_codeflow_root(&self) {
        self.write("README.md", CODEFLOW_README);
        self.git(&["add", "README.md"]);
        let tree = self.git(&["write-tree"]);
        let raw = self.root.parent().unwrap().join("root-commit");
        std::fs::write(&raw, format!("tree {tree}\n{CODEFLOW_ROOT_COMMIT}")).unwrap();
        let root = self.git(&["hash-object", "-t", "commit", "-w", raw.to_str().unwrap()]);
        assert_eq!(root, CODEFLOW_ROOT, "the rebuilt root must be CodeFlow's");
        self.git(&["update-ref", "refs/heads/main", &root]);
    }

    fn git(&self, args: &[&str]) -> String {
        run_git(&self.root, args)
    }

    fn write(&self, relative: &str, content: &str) {
        let full = self.root.join(relative);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, content).unwrap();
    }

    fn commit(&self, message: &str) -> String {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", message]);
        self.git(&["rev-parse", "HEAD"])
    }

    fn head(&self) -> String {
        self.git(&["rev-parse", "HEAD"])
    }

    /// A merge of `branch` into the checked-out branch; returns it.
    fn merge(&self, branch: &str) -> String {
        self.git(&[
            "merge",
            "-q",
            "--no-ff",
            "-m",
            &format!("merge: {branch}"),
            branch,
        ]);
        self.head()
    }

    /// Land `branch` on `line` by a merge and publish the line.
    fn land(&self, line: &str, branch: &str) -> String {
        self.git(&["switch", "-q", line]);
        let merge = self.merge(branch);
        self.git(&["push", "-q", "origin", line]);
        merge
    }

    /// On a task branch cut from `line`: build code, then complete `id`
    /// reviewed at that code commit; returns the reviewed commit.
    fn build_and_complete(&self, line: &str, id: &str, file: &str) -> String {
        let branch = format!("task/{id}-work");
        self.git(&["switch", "-q", "-C", &branch, line]);
        self.write(file, &format!("// {id}\n"));
        let reviewed = self.commit("feat: build the work");
        self.write(
            &path(id),
            &record(id, "complete", CRITERIA, &block(&reviewed)),
        );
        self.commit("docs(records): complete the task");
        reviewed
    }

    /// A planning pull request on `line` setting `id`'s criteria; returns
    /// the landing merge.
    fn amend_on_line(&self, line: &str, id: &str, criteria: &str) -> String {
        let branch = format!("plan/amend-{id}");
        self.git(&["switch", "-q", "-C", &branch, line]);
        let current = std::fs::read_to_string(self.root.join(path(id))).unwrap();
        self.write(&path(id), &current.replace(CRITERIA, criteria));
        self.commit("docs(records): amend the criterion");
        self.land(line, &branch)
    }

    /// Cut the release branch from main and publish it there.
    fn cut_release(&self) {
        self.git(&["switch", "-q", "-C", RELEASE, "main"]);
        self.git(&["push", "-q", "origin", RELEASE]);
    }

    /// Import the published tip of `line` into the release branch.
    fn import(&self, line: &str) -> String {
        self.git(&["switch", "-q", RELEASE]);
        self.git(&["fetch", "-q", "origin"]);
        self.git(&[
            "merge",
            "-q",
            "--no-ff",
            "-m",
            &format!("merge: import {line}"),
            &format!("origin/{line}"),
        ]);
        self.head()
    }

    /// `codeflow ci` on `base..head` for branch `branch` (into `into`), with
    /// `origin` as the destination.
    fn ci(&self, base: &str, head: &str, branch: &str, into: Option<&str>) -> (i32, String) {
        self.ci_with(base, head, branch, into, &[])
    }

    /// As [`Fx::ci`], with `extra` arguments such as a pull request body.
    fn ci_with(
        &self,
        base: &str,
        head: &str,
        branch: &str,
        into: Option<&str>,
        extra: &[&str],
    ) -> (i32, String) {
        let mut args = vec![
            "ci",
            "--base",
            base,
            "--head",
            head,
            "--branch",
            branch,
            "--destination",
            self.origin.to_str().unwrap(),
        ];
        if let Some(into) = into {
            args.extend(["--into", into]);
        }
        args.extend(extra);
        let out = clean_env(&mut Command::new(env!("CARGO_BIN_EXE_codeflow")))
            .args(&args)
            .current_dir(&self.root)
            .output()
            .unwrap();
        output(&out)
    }

    /// The release push as CI judges it: from the published release tip,
    /// with the push hand-off the hook passes (`--pushed-ref`), so a base
    /// that fresh lines share is not read as a line's tip (TSK-1155).
    fn ci_release(&self) -> (i32, String) {
        let published = self.git(&["rev-parse", &format!("origin/{RELEASE}")]);
        let pushed = format!("refs/heads/{RELEASE}");
        self.ci_with(
            &published,
            "HEAD",
            RELEASE,
            None,
            &["--pushed-ref", &pushed],
        )
    }

    /// The pre-push hook for pushing `local` to `branch`, which the
    /// destination holds at `remote` (all zeros for a new branch). A separate
    /// fixture ref already holds the candidate, isolating range checks from
    /// whole-tree validation of these intentionally minimal legacy records.
    /// Keep another commit checked out; a checkable candidate must run targets.
    fn pre_push(&self, branch: &str, local: &str, remote: &str) -> (i32, String) {
        self.pre_push_to(self.origin.to_str().unwrap(), branch, local, remote)
    }

    /// As [`Fx::pre_push`], pushing to `url` directly.
    fn pre_push_to(&self, url: &str, branch: &str, local: &str, remote: &str) -> (i32, String) {
        let back = self.git(&["rev-parse", "--abbrev-ref", "HEAD"]);
        let fixture_ref = format!("{local}:refs/heads/fixture/tree-{local}");
        self.git(&["push", "-q", "origin", &fixture_ref]);
        self.git(&["switch", "-q", "--detach", "main"]);
        let mut child = clean_env(&mut Command::new(env!("CARGO_BIN_EXE_codeflow")))
            .args(["git-hook", "pre-push", url, url])
            .current_dir(&self.root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(
                format!("refs/heads/{branch} {local} refs/heads/{branch} {remote}\n").as_bytes(),
            )
            .unwrap();
        let out = child.wait_with_output().unwrap();
        self.git(&["switch", "-q", &back]);
        output(&out)
    }

    /// The pre-push hook for the checked-out release head.
    fn pre_push_release(&self) -> (i32, String) {
        let local = self.head();
        let remote = self.git(&["rev-parse", &format!("origin/{RELEASE}")]);
        self.pre_push(RELEASE, &local, &remote)
    }

    /// `task status <id> complete` in the working tree.
    fn status_complete(&self, id: &str) -> (i32, String) {
        let out = clean_env(&mut Command::new(env!("CARGO_BIN_EXE_codeflow")))
            .args(["task", "status", id, "complete"])
            .current_dir(&self.root)
            .output()
            .unwrap();
        output(&out)
    }
}

fn run_git(dir: &Path, args: &[&str]) -> String {
    let out = clean_env(&mut Command::new("git"))
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

const SCOPE_LINE: &str = "release range ('";
/// What pre-push states for a release push: the scope `codeflow ci` then
/// judges, printed as a result, since a passing check relays only findings.
const RELEASE_PUSH: &str = "is a release branch: `codeflow ci` judges everything it adds to";
const NO_OWNER: &str = "no release-integration task to own it";

fn passes(result: &(i32, String), what: &str) {
    assert_eq!(result.0, 0, "{what}:\n{}", result.1);
}

fn blocks(result: &(i32, String), what: &str, needles: &[&str]) {
    assert_eq!(result.0, 1, "{what}:\n{}", result.1);
    for needle in needles {
        assert!(
            result.1.contains(needle),
            "{what}: missing {needle:?} in\n{}",
            result.1
        );
    }
}

// Unreadable history stops CI before any policy judgment, with exit 2.
fn cannot_verify(result: &(i32, String), what: &str, needles: &[&str]) {
    assert_eq!(result.0, 2, "{what}:\n{}", result.1);
    assert!(result.1.contains("cannot verify history"), "{}", result.1);
    for needle in needles {
        assert!(
            result.1.contains(needle),
            "{what}: missing {needle:?}: {}",
            result.1
        );
    }
}

/// The acceptance findings of one run: each rule with its message line.
fn findings(result: &(i32, String)) -> Vec<String> {
    let lines: Vec<&str> = result.1.lines().collect();
    let mut found: Vec<String> = lines
        .windows(2)
        .filter(|pair| {
            pair[0].contains("work.acceptance_binding") || pair[0].contains("work.criteria_frozen")
        })
        .map(|pair| {
            let rule = if pair[0].contains("work.criteria_frozen") {
                "work.criteria_frozen"
            } else {
                "work.acceptance_binding"
            };
            format!("{rule}: {}", pair[1].trim())
        })
        .collect();
    found.sort();
    found.dedup();
    found
}

/// Pre-push and CI on the same committed range return the same findings.
fn agree(fx: &Fx, what: &str) -> (i32, String) {
    let ci = fx.ci_release();
    let hook = fx.pre_push_release();
    assert_eq!(
        findings(&ci),
        findings(&hook),
        "{what}: CI and pre-push disagree\nCI:\n{}\npre-push:\n{}",
        ci.1,
        hook.1
    );
    assert_eq!(
        ci.0 == 0,
        hook.0 == 0,
        "{what}: exit codes differ\nCI:\n{}\npre-push:\n{}",
        ci.1,
        hook.1
    );
    assert!(
        ci.1.contains(SCOPE_LINE),
        "{what}: not judged as a release range:\n{}",
        ci.1
    );
    ci
}

// ---------------------------------------------------------------------------
// AC-1: brought completions and amendments
// ---------------------------------------------------------------------------

/// AC-1, AC-6's shape: two lines, each landing a task completed in its own
/// pull request, and a planning amendment on line A, are merged into a
/// release branch; the completions bind where they were introduced and the
/// amendment is brought. CI and pre-push agree and pass.
#[test]
fn two_lines_merged_into_a_release_bring_completions_and_an_amendment() {
    let fx = Fx::new(false);
    fx.build_and_complete(LINE_A, "TSK-001", "src/one.rs");
    fx.land(LINE_A, "task/TSK-001-work");
    fx.amend_on_line(LINE_A, "TSK-003", STRONGER);
    fx.build_and_complete(LINE_B, "TSK-002", "src/two.rs");
    fx.land(LINE_B, "task/TSK-002-work");
    fx.cut_release();
    fx.import(LINE_A);
    fx.import(LINE_B);
    let result = agree(&fx, "two lines");
    passes(&result, "two lines into a release");

    // The same imports as a pull request into main are judged under R-120.
    let into_main = fx.ci("main", "HEAD", RELEASE, Some("main"));
    passes(&into_main, "the release pull request into main");
    assert!(into_main.1.contains(SCOPE_LINE), "{}", into_main.1);
}

/// AC-1 negative twin: a criteria loosening reachable from line A's ref but
/// landed there by a merge that also changes code is refused as frozen when
/// it reaches the release line.
#[test]
fn a_criteria_change_landed_with_code_on_its_line_is_frozen() {
    let fx = Fx::new(false);
    // Bring TSK-003's current criteria into the release first.
    fx.cut_release();
    fx.git(&["switch", "-q", "-C", "task/TSK-001-mixed", LINE_A]);
    fx.write("src/mixed.rs", "// mixed\n");
    let current = std::fs::read_to_string(fx.root.join(path("TSK-003"))).unwrap();
    fx.write(&path("TSK-003"), &current.replace(CRITERIA, LOOSER));
    fx.commit("feat: code and a looser criterion");
    let landing = fx.land(LINE_A, "task/TSK-001-mixed");
    fx.import(LINE_A);
    let result = agree(&fx, "criteria landed with code");
    blocks(
        &result,
        "criteria landed with code",
        &[
            "work.criteria_frozen",
            &format!(
                "TSK-003 changes its criteria on its line at {}",
                &landing[..9]
            ),
            "which also changes src/mixed.rs",
        ],
    );
}

/// AC-1 negative twin (resolution 43): a planning pull request on line A
/// that reopens a completed task and changes its criteria is refused as
/// frozen when the release imports it. The reopen rule is judged before
/// the planning-only exemption, as the task pull request rule judges it
/// before the class exemptions.
#[test]
fn a_reopened_task_brought_with_changed_criteria_is_frozen() {
    let fx = Fx::new(false);
    fx.build_and_complete(LINE_A, "TSK-001", "src/one.rs");
    fx.land(LINE_A, "task/TSK-001-work");
    fx.git(&["switch", "-q", "-C", "plan/reopen-TSK-001", LINE_A]);
    fx.write(
        &path("TSK-001"),
        &record("TSK-001", "todo", LOOSER, "Reopened.\n"),
    );
    fx.commit("docs(records): reopen the task with a looser criterion");
    let landing = fx.land(LINE_A, "plan/reopen-TSK-001");
    fx.cut_release();
    fx.import(LINE_A);
    let result = agree(&fx, "reopened with changed criteria");
    blocks(
        &result,
        "reopened with changed criteria",
        &[
            "work.criteria_frozen",
            "TSK-001: a reopened task keeps its criteria",
            &format!("landed on its line at {}", &landing[..9]),
        ],
    );

    // Control: the same planning landing that changes the criteria of a
    // task it does not reopen stays exempt.
    let fx = Fx::new(false);
    fx.build_and_complete(LINE_A, "TSK-001", "src/one.rs");
    fx.land(LINE_A, "task/TSK-001-work");
    fx.amend_on_line(LINE_A, "TSK-003", STRONGER);
    fx.cut_release();
    fx.import(LINE_A);
    passes(
        &agree(&fx, "amended without a reopen"),
        "a planning amendment of an open task",
    );
}

/// TSK-229 review rounds 1 and 2: a planning amendment that also carries a
/// doc (ADR-0078) brings its criteria change into a release as a planning
/// landing; the same landing with `CLAUDE.md`, or with an instruction or
/// harness file inside a planning folder, stays frozen.
#[test]
fn an_amendment_carrying_a_doc_is_brought_into_a_release() {
    for (file, admitted) in [
        ("docs/reading.md", true),
        ("CLAUDE.md", false),
        ("docs/plan/AGENTS.md", false),
        ("project-management/AGENTS.md", false),
        ("docs/plan/.claude/settings.json", false),
    ] {
        let fx = Fx::new(false);
        fx.git(&["switch", "-q", "-C", "plan/amend-with-doc", LINE_A]);
        let current = std::fs::read_to_string(fx.root.join(path("TSK-003"))).unwrap();
        fx.write(&path("TSK-003"), &current.replace(CRITERIA, STRONGER));
        fx.write(file, "Read this.\n");
        fx.commit("docs(records): amend the criterion with its doc");
        let landing = fx.land(LINE_A, "plan/amend-with-doc");
        fx.cut_release();
        fx.import(LINE_A);
        let result = agree(&fx, file);
        if admitted {
            passes(&result, "an amendment with a doc");
        } else {
            blocks(
                &result,
                file,
                &[
                    "work.criteria_frozen",
                    &format!(
                        "TSK-003 changes its criteria on its line at {}",
                        &landing[..9]
                    ),
                ],
            );
        }
    }
}

/// TSK-229 review round 3: a planning landing that changes a document an
/// instruction link reaches through a folder link stays frozen in a
/// release, as its planning pull request was refused.
#[cfg(unix)]
#[test]
fn an_amendment_behind_a_link_chain_stays_frozen_in_a_release() {
    use std::os::unix::fs::symlink;
    let fx = Fx::new(false);
    fx.git(&["switch", "-q", "-C", "chore/link", LINE_A]);
    fx.write("docs/another/rules.md", "Rules.\n");
    fx.write("docs/another/subdir/keep.md", "Kept.\n");
    symlink("another/subdir", fx.root.join("docs/alias")).unwrap();
    symlink("docs/alias/../rules.md", fx.root.join("CLAUDE.md")).unwrap();
    fx.commit("docs: link the harness instructions");
    fx.land(LINE_A, "chore/link");
    fx.git(&["switch", "-q", "-C", "plan/amend-behind-a-link", LINE_A]);
    let current = std::fs::read_to_string(fx.root.join(path("TSK-003"))).unwrap();
    fx.write(&path("TSK-003"), &current.replace(CRITERIA, STRONGER));
    fx.write("docs/another/rules.md", "Other rules.\n");
    fx.commit("docs(records): amend the criterion behind a link");
    let landing = fx.land(LINE_A, "plan/amend-behind-a-link");
    fx.cut_release();
    fx.import(LINE_A);
    blocks(
        &agree(&fx, "a document behind a link chain"),
        "a document behind a link chain",
        &[
            "work.criteria_frozen",
            &format!(
                "TSK-003 changes its criteria on its line at {}",
                &landing[..9]
            ),
        ],
    );
}

/// TSK-229 review rounds 5 and 6: a planning landing that changes a link
/// whose name holds a backslash stays frozen in a release, as its planning
/// pull request was refused; the name is never rewritten before the check,
/// and the refusal names the link, not a plan file beside it.
#[cfg(unix)]
#[test]
fn an_amendment_that_moves_an_odd_link_stays_frozen_in_a_release() {
    use std::os::unix::fs::symlink;
    let fx = Fx::new(false);
    let link = fx.root.join("project-management/ref\\alias");
    fx.git(&["switch", "-q", "-C", "chore/link", LINE_A]);
    symlink("one", &link).unwrap();
    fx.commit("docs: add a link");
    fx.land(LINE_A, "chore/link");
    fx.git(&["switch", "-q", "-C", "plan/move-the-link", LINE_A]);
    let current = std::fs::read_to_string(fx.root.join(path("TSK-003"))).unwrap();
    fx.write(&path("TSK-003"), &current.replace(CRITERIA, STRONGER));
    fx.write("docs/plan/aaa.md", "A plan note.\n");
    std::fs::remove_file(&link).unwrap();
    symlink("two", &link).unwrap();
    fx.commit("docs(records): amend the criterion and move the link");
    let landing = fx.land(LINE_A, "plan/move-the-link");
    fx.cut_release();
    fx.import(LINE_A);
    blocks(
        &agree(&fx, "a moved link with a backslash"),
        "a moved link with a backslash",
        &[
            "work.criteria_frozen",
            &format!(
                "TSK-003 changes its criteria on its line at {}, which also changes project-management/ref\\\\alias",
                &landing[..9]
            ),
        ],
    );
}

/// A project config for the baseline fixtures to extend.
const PROJECT: &str = "schema_version = 1\ntier = \"full\"\nscaffold_version = \"3.0.0\"\nstack = \"rust\"\nareas = []\npolicy_armed = true\ngit_hooks = \"wired\"\npermission_preset = \"default\"\n";
/// The adoption marker line (SPC-013 R-120).
const MARKER: &str = "release_rules = 1\n";

/// Land a looser TSK-003 criterion with code on line A; returns the landing.
fn land_mixed(fx: &Fx, file: &str) -> String {
    fx.git(&["switch", "-q", "-C", "task/TSK-001-mixed", LINE_A]);
    fx.write(file, "// mixed\n");
    let current = std::fs::read_to_string(fx.root.join(path("TSK-003"))).unwrap();
    fx.write(&path("TSK-003"), &current.replace(CRITERIA, LOOSER));
    fx.commit("feat: code and a looser criterion");
    fx.land(LINE_A, "task/TSK-001-mixed")
}

/// Record `entries` (`line = "commit"` lines) as the release-rule cutoffs
/// on main, with the adoption marker in the same commit as the one-time
/// bridge asks, and publish main; returns main's new tip.
fn record_cutoffs(fx: &Fx, entries: &str) -> String {
    fx.git(&["switch", "-q", "main"]);
    fx.write(
        ".codeflow/project.toml",
        &format!("{PROJECT}{MARKER}\n[release_rule_baseline]\n{entries}"),
    );
    let tip = fx.commit("chore: record the release-rule cutoffs");
    fx.git(&["push", "-q", "origin", "main"]);
    tip
}

/// The refusal of a `key` entry naming `cutoff` for `line`, off that line's
/// first-parent chain: every release check refuses, whether or not a
/// finding uses the entry.
fn off_chain(key: &str, line: &str, cutoff: &str) -> String {
    format!(
        "`{key}` on main names {} as the cutoff of {line}, but {line}'s cutoff {} is not on its first-parent chain",
        &cutoff[..9],
        &cutoff[..9]
    )
}

fn frozen_at(landing: &str) -> String {
    format!(
        "TSK-003 changes its criteria on its line at {}",
        &landing[..9]
    )
}

/// The refusal of a `key` entry naming `cutoff` for `line` that meets every
/// other bridge condition but is not one of `CodeFlow`'s approved cutoffs.
fn unapproved(key: &str, line: &str, cutoff: &str) -> String {
    format!(
        "`{key}` on main names {} as the cutoff of {line}, which is not one of CodeFlow's approved cutoffs",
        &cutoff[..9]
    )
}

/// AC-14 (operator ruling, 2026-09-28; Codex round 5): a fork that keeps
/// `CodeFlow`'s root commit, as every fixture here does, and records a valid
/// release-rule cutoff at a covered landing gets no relief: the shipped
/// judge approves only `CodeFlow`'s own cutoffs, so CI and pre-push refuse
/// and list no legacy criteria change. The relief itself is tested in
/// `release_line_tests.rs` with the fixture's cutoffs approved.
#[test]
fn a_fork_keeping_codeflows_root_gets_no_rule_relief() {
    let fx = Fx::new(false);
    assert_eq!(
        fx.git(&["rev-list", "--max-parents=0", "main"]),
        CODEFLOW_ROOT
    );
    let landing = land_mixed(&fx, "src/mixed.rs");
    record_cutoffs(&fx, &format!("\"{LINE_A}\" = \"{landing}\"\n"));
    fx.cut_release();
    fx.import(LINE_A);
    let result = agree(&fx, "a fork's rule table");
    blocks(
        &result,
        "a fork's rule table",
        &[
            &unapproved("release_rule_baseline", LINE_A, &landing),
            "no consuming project can use one",
        ],
    );
    assert!(!result.1.contains("legacy criteria change"), "{}", result.1);
}

/// AC-10 negative twins: a cutoff recorded for another line, and a cutoff
/// from another line's chain, each off its line's chain.
#[test]
fn a_criteria_change_the_cutoff_does_not_cover_is_refused() {
    // The wrong line: the cutoff is recorded for line B, off its chain.
    let fx = Fx::new(false);
    let landing = land_mixed(&fx, "src/mixed.rs");
    record_cutoffs(&fx, &format!("\"{LINE_B}\" = \"{landing}\"\n"));
    fx.cut_release();
    fx.import(LINE_A);
    blocks(
        &agree(&fx, "wrong line"),
        "a cutoff recorded for another line",
        &[&off_chain("release_rule_baseline", LINE_B, &landing)],
    );

    // A cutoff from another line's chain that holds the landing (line B
    // synced line A): ancestry never puts it on line A's chain.
    let fx = Fx::new(false);
    land_mixed(&fx, "src/mixed.rs");
    fx.git(&["switch", "-q", LINE_B]);
    let sync = fx.merge(LINE_A);
    fx.git(&["push", "-q", "origin", LINE_B]);
    record_cutoffs(&fx, &format!("\"{LINE_A}\" = \"{sync}\"\n"));
    fx.cut_release();
    fx.import(LINE_A);
    blocks(
        &agree(&fx, "foreign cutoff"),
        "a cutoff from another line's chain",
        &[&off_chain("release_rule_baseline", LINE_A, &sync)],
    );
}

/// AC-10 negative twins, continued: a line rewritten so the cutoff left its
/// chain, a cutoff written only on the release branch, and a malformed
/// entry.
#[test]
fn a_moved_or_malformed_cutoff_covers_nothing() {
    // A rewrite: line A is rebuilt, so the recorded cutoff left its chain.
    let fx = Fx::new(false);
    let old = land_mixed(&fx, "src/mixed.rs");
    record_cutoffs(&fx, &format!("\"{LINE_A}\" = \"{old}\"\n"));
    fx.git(&["switch", "-q", LINE_A]);
    fx.git(&["reset", "-q", "--hard", "main~1"]);
    fx.git(&["push", "-q", "--force", "origin", LINE_A]);
    land_mixed(&fx, "src/rewritten.rs");
    fx.cut_release();
    fx.import(LINE_A);
    blocks(
        &agree(&fx, "rewrite"),
        "a rewritten line",
        &[&off_chain("release_rule_baseline", LINE_A, &old)],
    );

    // A cutoff written only on the pushed release branch is ignored.
    let fx = Fx::new(false);
    let landing = land_mixed(&fx, "src/mixed.rs");
    fx.cut_release();
    fx.import(LINE_A);
    fx.write(
        ".codeflow/project.toml",
        &format!("{PROJECT}\n[release_rule_baseline]\n\"{LINE_A}\" = \"{landing}\"\n"),
    );
    fx.commit("chore: move the cutoff on the release branch");
    blocks(
        &agree(&fx, "a spoofed cutoff"),
        "a cutoff on the pushed branch",
        &["work.criteria_frozen", &frozen_at(&landing)],
    );

    // A malformed entry at the default target fails closed.
    let fx = Fx::new(false);
    land_mixed(&fx, "src/mixed.rs");
    record_cutoffs(&fx, &format!("\"{LINE_A}\" = \"abc123\"\n"));
    fx.cut_release();
    fx.import(LINE_A);
    blocks(
        &agree(&fx, "a malformed cutoff"),
        "a malformed cutoff",
        &["release_rule_baseline entry for", "full 40-character"],
    );
}

/// Write main's project config with `marker` (a `release_rules` line, or
/// nothing) and publish main; returns main's new tip.
fn set_marker(fx: &Fx, marker: &str) -> String {
    fx.git(&["switch", "-q", "main"]);
    fx.write(".codeflow/project.toml", &format!("{PROJECT}{marker}"));
    fx.git(&["add", "-A"]);
    fx.git(&[
        "commit",
        "-q",
        "--allow-empty",
        "-m",
        "chore: write the project config",
    ]);
    let tip = fx.head();
    fx.git(&["push", "-q", "origin", "main"]);
    tip
}

/// AC-13, first condition: the adoption marker never decides whether
/// R-120 applies. The same criteria change landed with code is refused
/// the same way with no marker and with `release_rules = 1`.
#[test]
fn the_adoption_marker_never_decides_enforcement() {
    for marker in ["", "release_rules = 1\n"] {
        let fx = Fx::new(false);
        let landing = land_mixed(&fx, "src/mixed.rs");
        set_marker(&fx, marker);
        fx.cut_release();
        fx.import(LINE_A);
        blocks(
            &agree(&fx, "marker and enforcement"),
            &format!("marker `{}`", marker.trim()),
            &["work.criteria_frozen", &frozen_at(&landing)],
        );
    }
}

/// AC-13, second condition: once the default target carries
/// `release_rules = 1`, removing it, changing its value, removing and
/// re-adding it, or removing it on the judged range refuses every release
/// check, as a table edit does; so does a first appearance other than 1.
/// A marker kept as written passes.
#[test]
fn the_adoption_marker_is_written_once() {
    let judged = |changes: &[&str], on_release: bool| {
        let fx = Fx::new(false);
        fx.build_and_complete(LINE_A, "TSK-001", "src/one.rs");
        fx.land(LINE_A, "task/TSK-001-work");
        let mut tips = Vec::new();
        for marker in changes {
            tips.push(set_marker(&fx, marker));
        }
        fx.cut_release();
        fx.import(LINE_A);
        if on_release {
            fx.write(".codeflow/project.toml", PROJECT);
            tips.push(fx.commit("chore: drop the marker on the release line"));
        }
        (agree(&fx, "the adoption marker"), tips)
    };
    let one = "release_rules = 1\n";

    let (kept, _) = judged(&[one], false);
    passes(&kept, "a marker kept as written");

    let (result, tips) = judged(&[one, ""], false);
    let needle = format!(
        "set on main at {} is removed at {} on main",
        &tips[0][..9],
        &tips[1][..9]
    );
    blocks(
        &result,
        "the marker removed",
        &[&needle, "every release check refuses"],
    );

    let (result, tips) = judged(&[one, "release_rules = 2\n"], false);
    let needle = format!(
        "is changed to `release_rules = 2` at {} on main",
        &tips[1][..9]
    );
    blocks(&result, "the marker changed", &[&needle]);

    let (result, tips) = judged(&[one, "", one], false);
    let needle = format!("is removed at {} on main", &tips[1][..9]);
    blocks(&result, "the marker removed and re-added", &[&needle]);

    let (result, tips) = judged(&["release_rules = 0\n"], false);
    let needle = format!("first appears at {} as `release_rules = 0`", &tips[0][..9]);
    blocks(&result, "a first value other than 1", &[&needle]);

    let (result, tips) = judged(&[one], true);
    let needle = format!("is removed at {} in the judged range", &tips[1][..9]);
    blocks(
        &result,
        "the marker removed on the release line",
        &[&needle],
    );
}

/// `codeflow ci` on an empty release range at `dir`'s HEAD, asking `url`.
fn ci_empty_at(dir: &Path, url: &str) -> (i32, String) {
    ci_empty_with(dir, url, &[])
}

/// As [`ci_empty_at`], with `env` set for the run.
fn ci_empty_with(dir: &Path, url: &str, env: &[(&str, &str)]) -> (i32, String) {
    let tip = run_git(dir, &["rev-parse", "HEAD"]);
    output(
        &clean_env(&mut Command::new(env!("CARGO_BIN_EXE_codeflow")))
            .envs(env.iter().copied())
            .args([
                "ci",
                "--base",
                &tip,
                "--head",
                &tip,
                "--branch",
                RELEASE,
                "--destination",
                url,
            ])
            .current_dir(dir)
            .output()
            .unwrap(),
    )
}

/// AC-13, Codex R145-R5b-1: a shallow clone of a default target that
/// adopted the marker and later removed it cannot read adoption from its
/// truncated history, so CI and pre-push refuse and say how to fetch it;
/// never-adopted is not inferred either. Unshallowed, the same clone
/// names the removal.
#[test]
fn a_shallow_default_history_is_never_read_as_unadopted() {
    let fx = Fx::new(false);
    set_marker(&fx, "release_rules = 1\n");
    let removal = set_marker(&fx, "");
    let parent = fx.root.parent().unwrap();
    let url = format!("file://{}", fx.origin.display());
    codeflow_fixture::clone(parent, &url, "shallow")
        .depth(1)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .run();
    let shallow = parent.join("shallow");
    let cut = [
        "cannot verify history: this clone is shallow",
        "git fetch --unshallow",
    ];
    cannot_verify(&ci_empty_at(&shallow, &url), "shallow CI", &cut);
    let tip = run_git(&shallow, &["rev-parse", "HEAD"]);
    run_git(
        &shallow,
        &["commit", "-q", "--allow-empty", "-m", "docs: move off"],
    );
    blocks(
        &pre_push_new(&shallow, &url, RELEASE, &tip),
        "shallow pre-push",
        &cut,
    );
    run_git(&shallow, &["reset", "-q", "--hard", &tip]);
    run_git(&shallow, &["fetch", "-q", "--unshallow", "origin"]);
    blocks(
        &ci_empty_at(&shallow, &url),
        "unshallowed CI",
        &[&format!("is removed at {} on main", &removal[..9])],
    );
}

/// Codex R145-R6 reach: a shallow boundary inside the judged range, with
/// the default target's history whole and never adopted, refuses and says
/// the clone is shallow, not that criteria changed.
#[test]
fn a_shallow_boundary_in_the_range_is_named() {
    let fx = Fx::new(false);
    set_marker(&fx, "");
    fx.git(&["switch", "-q", "-c", RELEASE]);
    fx.write("project-management/notes.md", "release work\n");
    let boundary = fx.commit("docs: change release state");
    let tree = fx.git(&["rev-parse", "HEAD^{tree}"]);
    fx.git(&["switch", "-q", "main"]);
    fx.write("project-management/main-notes.md", "main progresses\n");
    let default = fx.commit("docs: progress main");
    fx.git(&["push", "-q", "origin", "main"]);
    let head = fx.git(&[
        "commit-tree",
        &tree,
        "-p",
        &boundary,
        "-p",
        &default,
        "-m",
        "docs: merge default",
    ]);
    fx.git(&["switch", "-q", "--detach", &head]);
    fx.write(".git/shallow", &format!("{boundary}\n"));
    cannot_verify(
        &fx.ci(&default, &head, RELEASE, None),
        "a boundary inside the range",
        &[
            "cannot verify history: this clone is shallow",
            "git fetch --unshallow",
        ],
    );
}

/// AC-13, Codex R145-R5b-1: a config object on the default target's
/// history that this clone lacks is never read as no marker. With the
/// adoption blob gone CI refuses as unreadable; with the exact bytes back
/// it names the removal.
#[test]
fn a_missing_config_object_is_never_read_as_absent() {
    let fx = Fx::new(false);
    let adopted = set_marker(&fx, "release_rules = 1\n");
    let removal = set_marker(&fx, "");
    let blob = fx.git(&["rev-parse", &format!("{adopted}:.codeflow/project.toml")]);
    let object = fx
        .root
        .join(".git/objects")
        .join(&blob[..2])
        .join(&blob[2..]);
    let saved = std::fs::read(&object).unwrap();
    std::fs::remove_file(&object).unwrap();
    let url = fx.origin.to_str().unwrap().to_string();
    blocks(
        &ci_empty_at(&fx.root, &url),
        "a missing adoption blob",
        &[
            &format!(
                ".codeflow/project.toml at {} (object {blob}) is not in this clone",
                &adopted[..9]
            ),
            &format!("`git cat-file -p {blob}` for a partial one"),
        ],
    );
    std::fs::write(&object, saved).unwrap();
    blocks(
        &ci_empty_at(&fx.root, &url),
        "the adoption blob restored",
        &[&format!("is removed at {} on main", &removal[..9])],
    );
}

/// AC-13, Codex R145-R6-1: a local graft that makes the default tip
/// parentless, or points it past adoption, changes what libgit2 walks
/// while the destination holds the same commits. Every release check
/// refuses and names the graft file, in CI and pre-push; with the graft
/// gone the removal is named again.
#[test]
fn a_graft_never_stands_in_for_recorded_history() {
    let fx = Fx::new(false);
    let before = fx.head();
    set_marker(&fx, "release_rules = 1\n");
    let removal = set_marker(&fx, "");
    let url = fx.origin.to_str().unwrap().to_string();
    let grafts = fx.root.join(".git/info/grafts");
    std::fs::create_dir_all(grafts.parent().unwrap()).unwrap();
    for graft in [format!("{removal}\n"), format!("{removal} {before}\n")] {
        std::fs::write(&grafts, &graft).unwrap();
        let needle = ["overlays its recorded history with the graft file"];
        cannot_verify(&ci_empty_at(&fx.root, &url), "grafted CI", &needle);
        fx.git(&["switch", "-q", LINE_A]);
        blocks(
            &pre_push_new(&fx.root, &url, RELEASE, &removal),
            "grafted pre-push",
            &needle,
        );
        fx.git(&["switch", "-q", "main"]);
    }
    std::fs::remove_file(&grafts).unwrap();
    blocks(
        &ci_empty_at(&fx.root, &url),
        "the graft removed",
        &[&format!("is removed at {} on main", &removal[..9])],
    );
}

/// AC-13, Codex R145-R6-1: a replace ref, under `refs/replace/` or the
/// base `GIT_REPLACE_REF_BASE` names, is a local overlay git follows, so
/// every release check refuses and names it, even over a valid history.
/// Without it the same history passes.
#[test]
fn a_replace_ref_never_stands_in_for_recorded_history() {
    let fx = Fx::new(false);
    set_marker(&fx, "release_rules = 1\n");
    let tip = set_marker(&fx, "release_rules = 1\nstack_note = \"kept\"\n");
    let url = fx.origin.to_str().unwrap().to_string();
    passes(&ci_empty_at(&fx.root, &url), "a kept marker, no overlay");
    fx.git(&["replace", "--graft", &tip]);
    let replacement = fx.git(&["rev-parse", &format!("refs/replace/{tip}")]);
    cannot_verify(
        &ci_empty_at(&fx.root, &url),
        "a replace ref",
        &[&format!("the replace ref refs/replace/{tip}")],
    );
    fx.git(&["switch", "-q", LINE_A]);
    blocks(
        &pre_push_new(&fx.root, &url, RELEASE, &tip),
        "a replace ref at pre-push",
        &["the replace ref refs/replace/"],
    );
    fx.git(&["switch", "-q", "main"]);
    fx.git(&["replace", "-d", &tip]);
    fx.git(&[
        "update-ref",
        &format!("refs/other-replace/{tip}"),
        &replacement,
    ]);
    cannot_verify(
        &ci_empty_with(
            &fx.root,
            &url,
            &[("GIT_REPLACE_REF_BASE", "refs/other-replace/")],
        ),
        "a replace ref under GIT_REPLACE_REF_BASE",
        &[&format!("the replace ref refs/other-replace/{tip}")],
    );
}

/// AC-13, Codex R145-R7-1: git reads `GIT_REPLACE_REF_BASE` as a literal
/// prefix, so `refs/custom` selects `refs/custom<id>` and `refs/prefix-`
/// selects `refs/prefix-<id>`. Each is refused in CI and pre-push over a
/// valid history that passes without it. Git 2.55 and later stop on a base
/// without a trailing slash instead of reading it; there the refusal is
/// git's own, and neither plane may pass.
#[test]
fn a_replace_ref_base_is_a_literal_prefix() {
    let fx = Fx::new(false);
    set_marker(&fx, "release_rules = 1\n");
    let tip = set_marker(&fx, "release_rules = 1\nstack_note = \"kept\"\n");
    let url = fx.origin.to_str().unwrap().to_string();
    fx.git(&["replace", "--graft", &tip]);
    let replacement = fx.git(&["rev-parse", &format!("refs/replace/{tip}")]);
    fx.git(&["replace", "-d", &tip]);
    passes(&ci_empty_at(&fx.root, &url), "no overlay");
    for base in ["refs/custom", "refs/prefix-"] {
        let name = format!("{base}{tip}");
        fx.git(&["update-ref", &name, &replacement]);
        let env = [("GIT_REPLACE_REF_BASE", base)];
        let read = clean_env(&mut Command::new("git"))
            .envs(env)
            .args(["cat-file", "-t", &tip])
            .current_dir(&fx.root)
            .output()
            .unwrap();
        let judged = |result: &(i32, String), what: &str, is_ci: bool| {
            if read.status.success() {
                if is_ci {
                    cannot_verify(result, what, &[&format!("the replace ref {name}")]);
                } else {
                    blocks(result, what, &[&format!("the replace ref {name}")]);
                }
            } else {
                assert_ne!(result.0, 0, "{what}: git refuses the base:\n{}", result.1);
                // A git that stops on the base can leave its index lock.
                let _ = std::fs::remove_file(fx.root.join(".git/index.lock"));
            }
        };
        judged(&ci_empty_with(&fx.root, &url, &env), base, true);
        fx.git(&["switch", "-q", LINE_A]);
        judged(
            &pre_push_new_with(&fx.root, &url, RELEASE, &tip, &env),
            &format!("{base} at pre-push"),
            false,
        );
        fx.git(&["switch", "-q", "main"]);
        fx.git(&["update-ref", "-d", &name]);
    }
}

/// Codex R145-R5-1, accepted as a trust boundary: `--advertisement-stdin`
/// is the pre-push hook's hand-off to its own `codeflow ci`, so no
/// scaffolded CI workflow, template or skill passes it, and hosted CI
/// always asks the destination itself.
#[test]
fn no_scaffolded_ci_passes_the_hooks_advertisement() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut pending = vec![repo.join("assets/base"), repo.join(".github")];
    let mut read = 0;
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else if let Ok(text) = std::fs::read_to_string(&path) {
                read += 1;
                assert!(
                    !text.contains("advertisement-stdin"),
                    "{} passes the hook's hand-off",
                    path.display()
                );
            }
        }
    }
    assert!(read > 50, "the scaffold was not found ({read} files)");
}

/// AC-3 (Codex R145-1): the freeze follows the record's identity, so
/// deleting a task record and re-creating it with looser criteria in a
/// later commit is refused, and so is the deletion alone.
#[test]
fn deleting_and_recreating_a_record_keeps_the_freeze() {
    let fx = Fx::new(false);
    fx.cut_release();
    let original = std::fs::read_to_string(fx.root.join(path("TSK-003"))).unwrap();
    std::fs::remove_file(fx.root.join(path("TSK-003"))).unwrap();
    let deleted = fx.commit("docs(records): drop TSK-003");
    fx.write(&path("TSK-003"), &original.replace(CRITERIA, LOOSER));
    let recreated = fx.commit("docs(records): bring TSK-003 back");
    blocks(
        &agree(&fx, "delete and recreate"),
        "a deleted and re-created record",
        &[
            &format!(
                "TSK-003 changes its criteria directly on the release line ({})",
                &deleted[..9]
            ),
            &format!(
                "TSK-003 changes its criteria directly on the release line ({})",
                &recreated[..9]
            ),
        ],
    );
}

/// AC-5 (Codex R145-2): a new release branch whose range the destination's
/// tips do not resolve is still judged or refused, never pushed unjudged.
#[test]
fn an_unresolved_new_release_branch_is_not_pushed_unjudged() {
    let zero = "0000000000000000000000000000000000000000";
    let fx = Fx::new(false);
    let parent = fx.root.parent().unwrap().to_path_buf();
    // A destination with unrelated history and a default it does not have.
    run_git(&parent, &["init", "-q", "-b", "other", "unrelated"]);
    let unrelated = parent.join("unrelated");
    std::fs::write(unrelated.join("x"), "x\n").unwrap();
    run_git(&unrelated, &["add", "-A"]);
    run_git(&unrelated, &["commit", "-q", "-m", "chore: unrelated"]);
    codeflow_fixture::clone(&parent, "unrelated", "dangling.git")
        .bare()
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .run();
    let dangling = parent.join("dangling.git");
    run_git(&dangling, &["symbolic-ref", "HEAD", "refs/heads/nope"]);
    let head = fx.head();
    let hook = fx.pre_push_to(dangling.to_str().unwrap(), RELEASE, &head, zero);
    blocks(
        &hook,
        "a dangling destination",
        &["ci.destination_unavailable", "default branch"],
    );

    // An empty destination: no default target to judge the release against.
    run_git(
        &parent,
        &["init", "-q", "--bare", "-b", "main", "empty.git"],
    );
    let empty = parent.join("empty.git");
    let hook = fx.pre_push_to(empty.to_str().unwrap(), RELEASE, &head, zero);
    blocks(&hook, "an empty destination", &["no default target yet"]);
    // An ordinary branch there keeps the note that CI checks it.
    let hook = fx.pre_push_to(empty.to_str().unwrap(), "feat/any", &head, zero);
    passes(&hook, "an ordinary branch to an empty destination");

    // A destination that does not answer cannot say which names its policy
    // makes release branches (Codex R145-R2-2): every name is refused.
    for name in [RELEASE, "feat/any", "feat/release-probe"] {
        let hook = fx.pre_push_to("/nonexistent/destination.git", name, &head, zero);
        blocks(
            &hook,
            "an unreachable destination",
            &["ci.destination_unavailable", "`git ls-remote` failed"],
        );
    }
}

/// AC-6, AC-9: a new release branch cut from the default target and
/// importing two lines meets the destination's history at several commits.
/// Its push is judged from the default target's tip, as its pull request
/// is, never from one line's tip, which would leave the default target's
/// own later history inside the range.
#[test]
fn a_new_release_branch_is_pushed_from_the_default_tip() {
    let zero = "0000000000000000000000000000000000000000";
    let fx = Fx::new(false);
    fx.build_and_complete(LINE_A, "TSK-001", "src/one.rs");
    fx.land(LINE_A, "task/TSK-001-work");
    fx.build_and_complete(LINE_B, "TSK-002", "src/two.rs");
    fx.land(LINE_B, "task/TSK-002-work");
    // The default target moves on after both lines were cut.
    fx.git(&["switch", "-q", "main"]);
    fx.write("docs/later.md", "later\n");
    let main = fx.commit("docs: a later page");
    fx.git(&["push", "-q", "origin", "main"]);
    fx.git(&["switch", "-q", "-C", RELEASE, "main"]);
    fx.import(LINE_A);
    fx.import(LINE_B);
    let head = fx.head();
    let hook = fx.pre_push(RELEASE, &head, zero);
    passes(&hook, "a new release branch of two imports");
    let judged = format!("{RELEASE_PUSH} main at {}", &main[..9]);
    assert!(hook.1.contains(&judged), "{}", hook.1);
    let ci = fx.ci("main", &head, RELEASE, Some("main"));
    assert_eq!(findings(&ci), findings(&hook), "{}\n{}", ci.1, hook.1);

    // An ordinary branch with the same shape keeps its boundary base.
    let hook = fx.pre_push("feat/two-lines", &head, zero);
    assert!(!hook.1.contains("is a release branch"), "{}", hook.1);
}

/// AC-5, AC-9 (Codex R145-R3-1): a release branch's push covers everything
/// it adds to the default target, however the destination already holds
/// its commits. A direct criteria weakening published under an ordinary
/// branch is refused when a release branch is pushed at that commit, and
/// when one more planning-only commit follows it.
#[test]
fn a_release_push_judges_all_it_adds_to_the_default_tip() {
    let zero = "0000000000000000000000000000000000000000";
    let fx = Fx::new(false);
    fx.git(&["switch", "-q", "-C", "plan/ordinary", "main"]);
    let text = std::fs::read_to_string(fx.root.join(path("TSK-001"))).unwrap();
    assert!(text.contains(CRITERIA), "{text}");
    fx.write(&path("TSK-001"), &text.replace(CRITERIA, LOOSER));
    fx.commit("docs(records): weaken a criterion");
    fx.git(&["push", "-q", "origin", "plan/ordinary"]);
    let frozen = "TSK-001 changes its criteria directly on the release line";

    // Already advertised under the ordinary name.
    let head = fx.head();
    let hook = fx.pre_push(RELEASE, &head, zero);
    blocks(&hook, "a release push of advertised history", &[frozen]);
    let ci = fx.ci("main", &head, RELEASE, Some("main"));
    assert_eq!(findings(&ci), findings(&hook), "{}\n{}", ci.1, hook.1);

    // One new commit after the advertised history.
    fx.write("project-management/note.md", "release metadata\n");
    let head = fx.commit("docs: a release note");
    let hook = fx.pre_push(RELEASE, &head, zero);
    blocks(
        &hook,
        "a release push one commit past advertised history",
        &[frozen],
    );

    // The same push as an existing release branch the destination holds.
    fx.git(&[
        "push",
        "-q",
        "origin",
        &format!("HEAD~1:refs/heads/{RELEASE}"),
    ]);
    let published = fx.git(&["rev-parse", "HEAD~1"]);
    let hook = fx.pre_push(RELEASE, &head, &published);
    blocks(&hook, "an update of a release branch holding it", &[frozen]);

    // Control: the ordinary branch is judged from what the destination holds.
    let hook = fx.pre_push("plan/ordinary-two", &head, zero);
    assert!(!hook.1.contains(frozen), "{}", hook.1);
}

/// AC-5 (Codex R145-3): an existing default target with no policy file
/// cannot say what its release branches are, so the check fails closed.
/// The pre-push hook in `dir` for a new branch `branch` at `local`,
/// pushed to `url`.
fn pre_push_new(dir: &Path, url: &str, branch: &str, local: &str) -> (i32, String) {
    pre_push_new_with(dir, url, branch, local, &[])
}

/// As [`pre_push_new`], with `env` set for the hook.
fn pre_push_new_with(
    dir: &Path,
    url: &str,
    branch: &str,
    local: &str,
    env: &[(&str, &str)],
) -> (i32, String) {
    let mut child = clean_env(&mut Command::new(env!("CARGO_BIN_EXE_codeflow")))
        .envs(env.iter().copied())
        .args(["git-hook", "pre-push", url, url])
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let zeros = "0".repeat(40);
    child
        .stdin
        .take()
        .unwrap()
        .write_all(format!("refs/heads/{branch} {local} refs/heads/{branch} {zeros}\n").as_bytes())
        .unwrap();
    output(&child.wait_with_output().unwrap())
}

/// A task branch that merges its own line again after other work landed
/// there pushes cleanly: what the faithful merges bring (another task's
/// criteria amendment and completion) is the line's, not the task's, so the
/// range starts at the newest line commit the destination holds, as its
/// pull request does. The branch was published before the first merge, so
/// the old head, the first merged line tip and the newest one all bound the
/// push. Both an update of the published branch and a first push are
/// checked. With no pull request body the branch is judged as its own task
/// (TSK-196): its own criteria edit passes and prints its delta for the
/// reviewer, while an edit to another task's frozen criteria is refused.
#[test]
fn a_task_branch_that_merges_its_line_is_judged_on_its_own_work() {
    let fx = Fx::new(false);
    let branch = "task/TSK-001-work";
    fx.git(&["switch", "-q", "-C", branch, LINE_A]);
    fx.write("src/one.rs", "// one\n");
    let published = fx.commit("feat: build the work");
    fx.git(&["push", "-q", "origin", branch]);

    // The line moves; the task merges it, then works on.
    fx.git(&["switch", "-q", "-C", "feat/line-work", LINE_A]);
    fx.write("src/line.rs", "// line\n");
    fx.commit("feat: line work");
    fx.land(LINE_A, "feat/line-work");
    fx.git(&["switch", "-q", branch]);
    fx.merge(LINE_A);
    fx.write("src/two.rs", "// two\n");
    fx.commit("feat: more work");

    // The line gains another task's criteria amendment and completion.
    fx.amend_on_line(LINE_A, "TSK-003", STRONGER);
    fx.build_and_complete(LINE_A, "TSK-003", "src/three.rs");
    fx.land(LINE_A, "task/TSK-003-work");
    fx.git(&["switch", "-q", branch]);
    let merged = fx.merge(LINE_A);
    let zeros = "0".repeat(40);
    passes(
        &fx.pre_push(branch, &merged, &published),
        "an update after merging the line",
    );
    passes(
        &fx.pre_push("task/TSK-001-again", &merged, &zeros),
        "a first push after merging the line",
    );

    let current = std::fs::read_to_string(fx.root.join(path("TSK-001"))).unwrap();
    fx.write(&path("TSK-001"), &current.replace(CRITERIA, LOOSER));
    let own = fx.commit("docs(records): loosen the criterion");
    let result = fx.pre_push(branch, &own, &published);
    passes(&result, "the task's own criteria edit");
    assert!(
        result.1.contains("TSK-001 criteria delta"),
        "the own edit prints its delta:\n{}",
        result.1
    );

    let other = std::fs::read_to_string(fx.root.join(path("TSK-003"))).unwrap();
    let looser = other.replace(CRITERIA, LOOSER);
    assert_ne!(looser, other, "TSK-003 holds its criteria:\n{other}");
    fx.write(&path("TSK-003"), &looser);
    let edited = fx.commit("docs(records): loosen another criterion");
    blocks(
        &fx.pre_push(branch, &edited, &published),
        "another task's criteria edit on the task branch",
        &["work.criteria_frozen", "TSK-003"],
    );
}

/// AC-5 (Codex round 4): a push of three branches asks the destination
/// once. The hook reads one advertisement and hands it to each `codeflow
/// ci` it runs, which does not ask again. A `git` shim on `PATH` counts the
/// `ls-remote` calls.
#[cfg(unix)]
#[test]
fn a_push_asks_the_destination_once() {
    use std::fmt::Write as _;
    use std::os::unix::fs::PermissionsExt as _;
    let fx = Fx::new(true);
    let shim = fx.root.parent().unwrap().join("shim");
    std::fs::create_dir_all(&shim).unwrap();
    let log = fx.root.parent().unwrap().join("git-calls.log");
    let real = String::from_utf8(
        Command::new("sh")
            .args(["-c", "command -v git"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    let wrapper = shim.join("git");
    std::fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nexec '{}' \"$@\"\n",
            log.display(),
            real.trim()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let head = fx.git(&["rev-parse", "main"]);
    let zeros = "0".repeat(40);
    let mut refs = String::new();
    for i in 0..3 {
        writeln!(
            refs,
            "refs/heads/main {head} refs/heads/feat/count-{i} {zeros}"
        )
        .unwrap();
    }
    let url = fx.origin.to_str().unwrap();
    let path = format!("{}:{}", shim.display(), std::env::var("PATH").unwrap());
    let mut child = clean_env(&mut Command::new(env!("CARGO_BIN_EXE_codeflow")))
        .args(["git-hook", "pre-push", url, url])
        .env("PATH", path)
        .current_dir(&fx.root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(refs.as_bytes())
        .unwrap();
    let result = output(&child.wait_with_output().unwrap());
    passes(&result, "three ordinary branches");
    let calls = std::fs::read_to_string(&log).unwrap();
    let asked: Vec<&str> = calls
        .lines()
        .filter(|line| line.contains("ls-remote"))
        .collect();
    assert_eq!(asked.len(), 1, "{asked:#?}\n{}", result.1);
}

/// AC-5 (Codex R145-R4-1): whether the release rules apply is read at the
/// destination's default tip even when this clone predates it. A clone cut
/// before `main` adopted durable work publishes an unowned code commit as
/// an ordinary branch, then pushes that head as a release branch without
/// fetching: the hook fetches the default tip, reads tracking there and
/// refuses. Where the project state there does not parse, the push is
/// refused too, and so is a state whose schema version this binary does
/// not support: an unreadable state never counts as off. Where `main`
/// never adopted durable work, the same push is ordinary.
#[test]
fn a_release_push_reads_tracking_at_a_default_tip_it_lacks() {
    let malformed = "tier = \"full\"\ntier = [\n";
    // Codex R145-R5-3: a state whose schema this binary does not support is
    // unsupported authority, never an untracked project.
    let unsupported = "schema_version = 99\ntier = \"minimal\"\nscaffold_version = \"future\"\nstack = \"rust\"\nareas = []\npolicy_armed = true\ngit_hooks = \"wired\"\npermission_preset = \"default\"\n";
    for (adopted, readable, broken) in [
        (true, true, ""),
        (true, false, malformed),
        (true, false, unsupported),
        (false, true, ""),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let origin = dir.path().join("origin.git");
        let url = origin.to_str().unwrap();
        run_git(
            dir.path(),
            &["init", "-q", "--bare", "-b", "main", "origin.git"],
        );
        let up = dir.path().join("up");
        std::fs::create_dir_all(&up).unwrap();
        let write = |root: &Path, relative: &str, content: &str| {
            let full = root.join(relative);
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            std::fs::write(full, content).unwrap();
        };
        run_git(&up, &["init", "-q", "-b", "main"]);
        write(
            &up,
            ".codeflow/policy.json",
            "{\n  \"schema_version\": 1,\n  \"git\": {\"product_paths\": [\"src/**\"]}\n}\n",
        );
        write(&up, "src/lib.rs", "pub fn base() {}\n");
        run_git(&up, &["add", "-A"]);
        run_git(&up, &["commit", "-q", "-m", "chore: start"]);
        run_git(&up, &["push", "-q", url, "main"]);
        codeflow_fixture::clone(dir.path(), url, "client")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .run();
        let client = dir.path().join("client");
        if adopted && !readable {
            write(&up, ".codeflow/project.toml", broken);
            run_git(&up, &["add", "-A"]);
            run_git(&up, &["commit", "-q", "-m", "chore: break the state"]);
            run_git(&up, &["push", "-q", url, "main"]);
        } else if adopted {
            write(&up, "project-management/epics/EPC-001.md", &epic("EPC-001"));
            write(
                &up,
                &path("TSK-001"),
                &record("TSK-001", "todo", CRITERIA, "Pending.\n"),
            );
            run_git(&up, &["add", "-A"]);
            run_git(&up, &["commit", "-q", "-m", "docs: plan the work"]);
            run_git(&up, &["push", "-q", url, "main"]);
        }
        let tip = run_git(&up, &["rev-parse", "HEAD"]);

        run_git(&client, &["switch", "-q", "-c", "feat/unowned"]);
        write(&client, "src/unowned.rs", "// unowned\n");
        run_git(&client, &["add", "-A"]);
        run_git(&client, &["commit", "-q", "-m", "feat: unowned change"]);
        run_git(&client, &["push", "-q", "origin", "feat/unowned"]);
        let head = run_git(&client, &["rev-parse", "HEAD"]);
        assert_eq!(
            run_git_status(&client, &["cat-file", "-e", &format!("{tip}^{{commit}}")]),
            !adopted,
            "the clone must lack the adopted default tip"
        );

        let pushed = pre_push_new(&client, url, "integration/release-unseen", &head);
        if !readable {
            let why = if broken == unsupported {
                "unsupported CodeFlow state schema version 99"
            } else {
                ".codeflow/project.toml"
            };
            blocks(
                &pushed,
                "an unreadable state at the default tip",
                &[
                    "whether the release rules apply to 'integration/release-unseen' cannot be read",
                    why,
                ],
            );
        } else if adopted {
            blocks(
                &pushed,
                "a release push past an unseen adoption",
                &[NO_OWNER],
            );
        } else {
            passes(
                &pushed,
                "a release push where main never adopted durable work",
            );
        }
    }
}

#[test]
fn a_default_target_without_a_policy_fails_closed() {
    let fx = Fx::new(false);
    fx.git(&["switch", "-q", "main"]);
    std::fs::remove_file(fx.root.join(".codeflow/policy.json")).unwrap();
    fx.commit("chore: drop the policy");
    fx.git(&["push", "-q", "origin", "main"]);
    fx.cut_release();
    fx.import(LINE_A);
    blocks(
        &fx.ci("main", "HEAD", RELEASE, None),
        "no policy at the default target",
        &["cannot be decided", ".codeflow/policy.json is missing"],
    );
}

/// AC-5 (Codex R145-R2-3): a task that targets the release branch, not the
/// release-integration owner, gets the same binding from `task status` on
/// its fix branch as CI gives its pull request into the release branch.
#[test]
fn a_completion_into_the_release_branch_binds_alike_in_status_and_ci() {
    let fx = Fx::new(false);
    fx.cut_release();
    fx.git(&["switch", "-q", "main"]);
    fx.write(
        &path("TSK-006"),
        &task("TSK-006", None, RELEASE, "todo", CRITERIA, "Pending.\n", ""),
    );
    fx.commit("docs(records): plan a release fix");
    fx.git(&["push", "-q", "origin", "main"]);
    fx.git(&["switch", "-q", RELEASE]);
    fx.git(&["merge", "-q", "--no-ff", "-m", "merge: sync main", "main"]);
    fx.git(&["push", "-q", "origin", RELEASE]);
    fx.git(&["switch", "-q", "-C", "side", RELEASE]);
    fx.write("src/side.rs", "// side\n");
    let reviewed = fx.commit("fix: the reviewed side");
    fx.git(&["switch", "-q", "-C", "task/TSK-006-fix", RELEASE]);
    fx.write("src/other.rs", "// other\n");
    fx.commit("fix: another change");
    fx.merge("side");
    let proposed = |status: &str| {
        task(
            "TSK-006",
            None,
            RELEASE,
            status,
            CRITERIA,
            &block(&reviewed),
            "",
        )
    };
    fx.write(&path("TSK-006"), &proposed("todo"));
    let needle = format!("changed between the reviewed commit {reviewed} and ");
    blocks(
        &fx.status_complete("TSK-006"),
        "the verb",
        &[&needle, "first: src/other.rs"],
    );
    fx.write(&path("TSK-006"), &proposed("complete"));
    fx.commit("docs(records): complete TSK-006");
    blocks(
        &fx.ci(RELEASE, "HEAD", "task/TSK-006-fix", Some(RELEASE)),
        "CI into the release branch",
        &[&needle, "first: src/other.rs"],
    );
}

/// AC-5, AC-7 (Codex R145-4): the release-integration task's completion on
/// a fix branch binds to the head in `task status` as in CI into the
/// release branch; a clean merge of the reviewed side does not carry it.
#[test]
fn the_release_owner_binds_at_the_head_in_task_status() {
    let fx = Fx::new(true);
    fx.cut_release();
    fx.git(&["push", "-q", "origin", RELEASE]);
    fx.git(&["switch", "-q", "-C", "side", RELEASE]);
    fx.write("src/side.rs", "// side\n");
    let reviewed = fx.commit("fix: the reviewed side");
    fx.git(&["switch", "-q", "-C", "task/TSK-009-fix", RELEASE]);
    fx.write("src/other.rs", "// other\n");
    fx.commit("fix: another change");
    fx.merge("side");
    fx.write(
        &path(HOLDER),
        &record(HOLDER, "todo", CRITERIA, &block(&reviewed)),
    );
    let needle = format!("changed between the reviewed commit {reviewed} and ");
    blocks(
        &fx.status_complete(HOLDER),
        "the verb",
        &[&needle, "first: src/other.rs"],
    );
    fx.write(
        &path(HOLDER),
        &record(HOLDER, "complete", CRITERIA, &block(&reviewed)),
    );
    fx.commit("docs(records): complete the release integration");
    blocks(
        &fx.ci(RELEASE, "HEAD", "task/TSK-009-fix", Some(RELEASE)),
        "CI into the release branch",
        &[&needle, "first: src/other.rs"],
    );
}

/// AC-1: a completion made on its line after the task's landing merge binds
/// when the reviewed commit precedes the merge's second parent by status and
/// Closeout changes only, and is refused when an intervening commit touches
/// anything else (TSK-037's shape: a criterion ticked and a sentence
/// changed after review).
#[test]
fn a_late_completion_binds_through_a_closeout_only_ancestor() {
    for (what, intervening, refused) in [
        ("closeout only", None, false),
        (
            "a description change",
            Some(("Work.\n", "Other work.\n")),
            true,
        ),
        (
            "a criterion change",
            Some(("shall work.", "shall work well.")),
            true,
        ),
    ] {
        let fx = Fx::new(false);
        fx.git(&["switch", "-q", "-C", "task/TSK-001-work", LINE_A]);
        fx.write("src/one.rs", "// one\n");
        let reviewed = fx.commit("feat: build the work");
        let mut later = record(
            "TSK-001",
            "todo",
            CRITERIA,
            "Reviewed; waiting for the gate.\n",
        );
        if let Some((from, to)) = intervening {
            later = later.replace(from, to);
        }
        fx.write(&path("TSK-001"), &later);
        fx.commit("docs(records): note the review");
        let landing = fx.land(LINE_A, "task/TSK-001-work");
        // The late completion on the line: a planning pull request.
        fx.git(&["switch", "-q", "-C", "plan/complete-tsk001", LINE_A]);
        let done = later
            .replace("status: todo", "status: complete")
            .replace("Reviewed; waiting for the gate.\n", &block(&reviewed));
        fx.write(&path("TSK-001"), &done);
        fx.commit("docs(records): complete TSK-001");
        let on_line = fx.ci(LINE_A, "HEAD", "plan/complete-tsk001", Some(LINE_A));
        fx.land(LINE_A, "plan/complete-tsk001");
        fx.cut_release();
        fx.import(LINE_A);
        let result = agree(&fx, what);
        if refused {
            let needle = format!("the landing merge {landing} brings");
            blocks(&on_line, what, &["work.acceptance_binding", &needle]);
            blocks(&result, what, &["work.acceptance_binding", &needle]);
        } else {
            passes(&on_line, what);
            passes(&result, what);
        }
    }
}

// ---------------------------------------------------------------------------
// AC-2 and AC-3: direct completions and direct criteria changes
// ---------------------------------------------------------------------------

/// AC-2: a completion committed directly on the release line with code
/// after it is refused; the same completion as a prospective one through
/// `task status complete` gets the same finding. A completion at the head
/// passes both.
#[test]
fn a_direct_completion_binds_to_the_release_head() {
    let fx = Fx::new(true);
    fx.cut_release();
    fx.import(LINE_A);
    fx.write("src/fix.rs", "// fix\n");
    let reviewed = fx.commit("fix: integrate");
    fx.write(
        &path("TSK-002"),
        &record("TSK-002", "todo", CRITERIA, &block(&reviewed)),
    );
    let verb = fx.status_complete("TSK-002");
    passes(&verb, "the verb at the reviewed head");
    let made = fx.commit("docs(records): complete TSK-002 on the release line");
    fx.write("src/later.rs", "// later\n");
    let later = fx.commit("fix: a later change");
    let result = agree(&fx, "a direct completion followed by code");
    let needle = format!("changed between the reviewed commit {reviewed} and ");
    // The finding names the commit that made the completion, and the path
    // report shows how each commit was judged.
    let named = format!(
        "TSK-002 (completed directly on the release line at {}): 1 path {needle}",
        &made[..9]
    );
    let completion = format!(
        "release path: {}: direct commit, planning records only",
        &made[..9]
    );
    let code = format!("release path: {}: direct commit, direct work", &later[..9]);
    blocks(
        &result,
        "a direct completion followed by code",
        &[&named, &completion, &code],
    );

    // The verb, given the same completion with the later code as HEAD,
    // returns the same finding.
    fx.git(&["reset", "-q", "--hard", "HEAD~2"]);
    fx.write("src/later.rs", "// later\n");
    fx.commit("fix: a later change");
    fx.write(
        &path("TSK-002"),
        &record("TSK-002", "todo", CRITERIA, &block(&reviewed)),
    );
    let verb = fx.status_complete("TSK-002");
    blocks(
        &verb,
        "the verb after later code",
        &[&format!("TSK-002: 1 path {needle}"), "first: src/later.rs"],
    );

    // Control: a task already complete gets the status refusal, apart from
    // any acceptance finding.
    fx.git(&["checkout", "-q", "--", "."]);
    fx.write(
        &path("TSK-002"),
        &record("TSK-002", "complete", CRITERIA, &block(&reviewed)),
    );
    fx.commit("docs(records): complete TSK-002");
    let again = fx.status_complete("TSK-002");
    assert_eq!(again.0, 1, "{}", again.1);
    assert!(again.1.contains("already complete"), "{}", again.1);
    assert!(!again.1.contains("work.acceptance_binding"), "{}", again.1);
}

/// How a line repairs a completion it landed without a valid binding.
#[derive(Clone, Copy, PartialEq)]
enum Repair {
    /// Reopened by a planning pull request and completed again at the
    /// reviewed head of a task pull request.
    Valid,
    /// The same, with the new block naming a reviewed commit that code
    /// follows.
    Invalid,
    /// The valid repair, reaching the release only through another line
    /// that synced it.
    ThroughAnotherLine,
}

/// `codeflow` with `args` in the fixture.
fn verb(fx: &Fx, args: &[&str]) -> (i32, String) {
    let out = clean_env(&mut Command::new(env!("CARGO_BIN_EXE_codeflow")))
        .args(args)
        .current_dir(&fx.root)
        .output()
        .unwrap();
    output(&out)
}

/// The release judged after line A landed TSK-001 completed with code
/// between its reviewed commit and the completion, the release imported
/// that, and line A then repaired it as `repair` says; returns the release
/// pull request's result.
fn after_a_brought_repair(repair: Repair) -> (i32, String) {
    let fx = Fx::new(false);
    fx.git(&["switch", "-q", "-C", "task/TSK-001-work", LINE_A]);
    fx.write("src/one.rs", "// one\n");
    let reviewed = fx.commit("feat: build the work");
    fx.write("src/late.rs", "// late\n");
    fx.commit("feat: a late change");
    fx.write(
        &path("TSK-001"),
        &record("TSK-001", "complete", CRITERIA, &block(&reviewed)),
    );
    fx.commit("docs(records): complete the task");
    fx.land(LINE_A, "task/TSK-001-work");
    fx.cut_release();
    fx.import(LINE_A);
    let first = fx.ci("main", "HEAD", RELEASE, Some("main"));
    blocks(
        &first,
        "the brought completion with a late change",
        &["TSK-001", "first: src/late.rs"],
    );

    // Line A reopens the task by a planning pull request, then completes
    // it again at the reviewed head of a task pull request.
    fx.git(&["switch", "-q", "-C", "plan/reopen-TSK-001", LINE_A]);
    let reopened = verb(
        &fx,
        &[
            "task",
            "status",
            "TSK-001",
            "todo",
            "--reason",
            "late change",
        ],
    );
    passes(&reopened, "the reopen verb");
    fx.commit("docs(records): reopen TSK-001");
    fx.land(LINE_A, "plan/reopen-TSK-001");
    fx.git(&["switch", "-q", "-C", "task/TSK-001-again", LINE_A]);
    let before = fx.head();
    fx.write("src/late.rs", "// late, reviewed\n");
    let again = fx.commit("fix: review the late change");
    let yaml = fx.root.parent().unwrap().join("again.yaml");
    std::fs::write(
        &yaml,
        format!(
            "acceptance:\n  reviewed: {again}\n  review: https://example.test/pr/2#review\n  criteria:\n    AC-1: verified | cargo test | 3 passed\n    AC-2: verified | journey ran\n  journey: verified | tests/journey.rs\n  not_verified: none\n  follow_ups: none: nothing deferred\n  verdict: approved\n"
        ),
    )
    .unwrap();
    let completed = verb(
        &fx,
        &[
            "task",
            "status",
            "TSK-001",
            "complete",
            "--acceptance",
            yaml.to_str().unwrap(),
        ],
    );
    passes(&completed, "the re-completion verb");
    fx.commit("docs(records): complete TSK-001 again");
    if repair == Repair::Invalid {
        let file = fx.root.join(path("TSK-001"));
        let text = std::fs::read_to_string(&file).unwrap();
        let named = format!("reviewed: {again}");
        assert!(text.contains(&named), "{text}");
        std::fs::write(&file, text.replace(&named, &format!("reviewed: {before}"))).unwrap();
        fx.commit("docs(records): name the earlier reviewed commit");
    }
    fx.land(LINE_A, "task/TSK-001-again");
    let line = if repair == Repair::ThroughAnotherLine {
        fx.git(&["switch", "-q", LINE_B]);
        fx.merge(LINE_A);
        fx.git(&["push", "-q", "origin", LINE_B]);
        LINE_B
    } else {
        LINE_A
    };
    fx.import(line);
    fx.ci("main", "HEAD", RELEASE, Some("main"))
}

/// AC-1, AC-11: a later completion brought from the task's own line that
/// binds where it was introduced there supersedes an earlier brought
/// completion; the earlier one is never accepted. An invalid later one, or
/// one reaching the release through another line, leaves the refusal.
#[test]
fn a_valid_re_completion_from_its_line_supersedes_a_brought_one() {
    let old = "first: src/late.rs";
    let count = |result: &(i32, String)| {
        findings(result)
            .iter()
            .filter(|found| found.contains("TSK-001") && found.contains(old))
            .count()
    };
    let valid = after_a_brought_repair(Repair::Valid);
    passes(&valid, "a valid re-completion from its own line");
    assert_eq!(count(&valid), 0, "{}", valid.1);

    // The old completion's finding stays beside the new one's.
    let invalid = after_a_brought_repair(Repair::Invalid);
    blocks(
        &invalid,
        "an invalid re-completion from its own line",
        &[old],
    );
    assert_eq!(count(&invalid), 2, "{}", invalid.1);

    let other = after_a_brought_repair(Repair::ThroughAnotherLine);
    blocks(&other, "a re-completion through another line", &[old]);
    assert_eq!(count(&other), 1, "{}", other.1);
}

/// Line A lands, one after another, TSK-001 completed with code between
/// its reviewed commit and the completion (L1), then reopened and
/// completed again at its reviewed head (L2), then completed once more
/// with a block naming a reviewed commit that new code follows (L3). The
/// release imports L1. Returns the fixture and the L2 and L3 tips.
fn three_completions_on_line_a() -> (Fx, String, String) {
    let fx = Fx::new(false);
    fx.git(&["switch", "-q", "-C", "task/TSK-001-work", LINE_A]);
    fx.write("src/one.rs", "// one\n");
    let reviewed = fx.commit("feat: build the work");
    fx.write("src/late.rs", "// late\n");
    fx.commit("feat: a late change");
    fx.write(
        &path("TSK-001"),
        &record("TSK-001", "complete", CRITERIA, &block(&reviewed)),
    );
    fx.commit("docs(records): complete the task");
    fx.land(LINE_A, "task/TSK-001-work");
    fx.cut_release();
    fx.import(LINE_A);

    fx.git(&["switch", "-q", "-C", "plan/reopen-TSK-001", LINE_A]);
    let reopened = verb(
        &fx,
        &[
            "task",
            "status",
            "TSK-001",
            "todo",
            "--reason",
            "late change",
        ],
    );
    passes(&reopened, "the reopen verb");
    fx.commit("docs(records): reopen TSK-001");
    fx.land(LINE_A, "plan/reopen-TSK-001");
    fx.git(&["switch", "-q", "-C", "task/TSK-001-again", LINE_A]);
    fx.write("src/late.rs", "// late, reviewed\n");
    let again = fx.commit("fix: review the late change");
    let yaml = fx.root.parent().unwrap().join("again.yaml");
    std::fs::write(
        &yaml,
        format!(
            "acceptance:\n  reviewed: {again}\n  review: https://example.test/pr/2#review\n  criteria:\n    AC-1: verified | cargo test | 3 passed\n    AC-2: verified | journey ran\n  journey: verified | tests/journey.rs\n  not_verified: none\n  follow_ups: none: nothing deferred\n  verdict: approved\n"
        ),
    )
    .unwrap();
    let completed = verb(
        &fx,
        &[
            "task",
            "status",
            "TSK-001",
            "complete",
            "--acceptance",
            yaml.to_str().unwrap(),
        ],
    );
    passes(&completed, "the re-completion verb");
    fx.commit("docs(records): complete TSK-001 again");
    let l2 = fx.land(LINE_A, "task/TSK-001-again");

    fx.git(&["switch", "-q", "-C", "task/TSK-001-third", LINE_A]);
    fx.write("src/newlate.rs", "// new, unreviewed\n");
    fx.commit("feat: a change after the review");
    let file = fx.root.join(path("TSK-001"));
    let text = std::fs::read_to_string(&file).unwrap();
    let named = format!("reviewed: {again}");
    assert!(text.contains(&named), "{text}");
    std::fs::write(&file, text.replace(&named, &format!("reviewed: {l2}"))).unwrap();
    fx.commit("docs(records): name the line's reviewed commit");
    let l3 = fx.land(LINE_A, "task/TSK-001-third");
    fx.git(&["switch", "-q", RELEASE]);
    fx.git(&["fetch", "-q", "origin"]);
    (fx, l2, l3)
}

/// AC-8, AC-11 (Codex R145-R3-2): an octopus that names the task line's
/// newest tip and, as a later parent, an older tip of the same line cannot
/// make the older completion the expected import or the one in force: the
/// merge restoring it is a resolution, and L3's invalid completion stands.
/// The real git merge of the same tips is the control.
#[test]
fn an_older_octopus_parent_cannot_hide_a_newer_completion() {
    let needle = "first: src/newlate.rs";
    let (fx, l2, l3) = three_completions_on_line_a();
    let release = fx.head();
    // The real merge: git drops L2, which L3 contains.
    fx.git(&["merge", "-q", "--no-ff", "-m", "merge: import", &l3, &l2]);
    let control = fx.ci("main", "HEAD", RELEASE, Some("main"));
    blocks(&control, "the real merge of both tips", &[needle]);

    // The synthetic octopus: L3's tree with L2's record, parents in the
    // order release, L3, L2.
    fx.git(&["reset", "-q", "--hard", &release]);
    fx.git(&["merge", "-q", "--no-ff", "--no-commit", &l3]);
    let older = fx.git(&["show", &format!("{l2}:{}", path("TSK-001"))]);
    fx.write(&path("TSK-001"), &format!("{older}\n"));
    fx.git(&["add", "-A"]);
    let tree = fx.git(&["write-tree"]);
    fx.git(&["merge", "--abort"]);
    let octopus = fx.git(&[
        "commit-tree",
        &tree,
        "-p",
        &release,
        "-p",
        &l3,
        "-p",
        &l2,
        "-m",
        "merge: import line A",
    ]);
    fx.git(&["reset", "-q", "--hard", &octopus]);
    let result = fx.ci("main", "HEAD", RELEASE, Some("main"));
    // The earlier completion's finding still stands.
    blocks(
        &result,
        "the octopus restoring L2",
        &["TSK-001", "first: src/late.rs"],
    );
    assert!(
        result.1.contains(&format!(
            "release path: {}: import with 1 resolved path(s)",
            &octopus[..9]
        )),
        "{}",
        result.1
    );
    let pushed = fx.pre_push(
        RELEASE,
        &octopus,
        &fx.git(&["rev-parse", &format!("origin/{RELEASE}")]),
    );
    assert_eq!(pushed.0, 1, "{}", pushed.1);
}

/// Merge `side` into the checked-out branch, taking `side`'s entry for a
/// path that conflicts; returns the merge.
fn merge_take(fx: &Fx, side: &str) -> String {
    if !run_git_status(&fx.root, &["merge", "-q", "--no-ff", "--no-commit", side]) {
        for file in fx.git(&["diff", "--name-only", "--diff-filter=U"]).lines() {
            fx.git(&["checkout", "-q", "--theirs", "--", file]);
            fx.git(&["add", "--", file]);
        }
    }
    fx.commit(&format!("merge: take {side}"))
}

/// A merge commit of `tree` with `parents`, checked out on the release
/// branch; asserts git's own merge of the same parents writes that tree,
/// so the merge is a faithful import.
fn faithful_merge(fx: &Fx, tree: &str, parents: &[&str]) -> String {
    fx.git(&["switch", "-q", "--detach", parents[0]]);
    let mut args = vec!["merge", "-q", "--no-ff", "--no-commit"];
    args.extend_from_slice(&parents[1..]);
    fx.git(&args);
    assert_eq!(
        fx.git(&["write-tree"]),
        tree,
        "git merges {parents:?} to another tree"
    );
    fx.git(&["merge", "--abort"]);
    let mut args = vec!["commit-tree", tree];
    for parent in parents {
        args.extend(["-p", parent]);
    }
    args.extend(["-m", "merge: import"]);
    let merge = fx.git(&args);
    fx.git(&["switch", "-q", RELEASE]);
    fx.git(&["reset", "-q", "--hard", &merge]);
    merge
}

/// AC-11 (Codex round 4): both supersession guards are reachable through
/// faithful imports. Line A lands TSK-001 three times: L1 with a late
/// unreviewed change, L2 a valid repair, L3 a stale completion after new
/// code. Line B takes A at L3, then a merge with L2 restores L2's record.
/// - Newest parent: the release imports L3 and B together. L2's record
///   arrives through B, but A's newest parent is L3, whose record differs,
///   so L1's finding stands.
/// - Order: the release first imports L3, then B together with the older
///   L2. L2's completion lands before L3's on A, so it cannot supersede
///   L3's finding.
#[test]
fn both_supersession_guards_hold_through_faithful_imports() {
    let fx = Fx::new(false);
    fx.git(&["switch", "-q", "-C", "task/TSK-001-work", LINE_A]);
    fx.write("src/one.rs", "// one\n");
    let reviewed = fx.commit("feat: build the work");
    fx.write("src/late.rs", "// late\n");
    fx.commit("feat: a late change");
    fx.write(
        &path("TSK-001"),
        &record("TSK-001", "complete", CRITERIA, &block(&reviewed)),
    );
    fx.commit("docs(records): complete the task");
    fx.land(LINE_A, "task/TSK-001-work");
    fx.cut_release();
    let release_l1 = fx.import(LINE_A);

    fx.git(&["switch", "-q", "-C", "task/TSK-001-repair", LINE_A]);
    fx.write(
        &path("TSK-001"),
        &record("TSK-001", "todo", CRITERIA, "Pending.\n"),
    );
    fx.write("src/late.rs", "// late, reviewed\n");
    let repaired = fx.commit("fix: review the late change");
    fx.write(
        &path("TSK-001"),
        &record("TSK-001", "complete", CRITERIA, &block(&repaired)),
    );
    fx.commit("docs(records): complete the repair");
    let l2 = fx.land(LINE_A, "task/TSK-001-repair");

    fx.git(&["switch", "-q", "-C", "task/TSK-001-third", LINE_A]);
    fx.write("src/newlate.rs", "// new, unreviewed\n");
    fx.commit("feat: a change after the review");
    let main = fx.git(&["rev-parse", "main"]);
    fx.write(
        &path("TSK-001"),
        &record("TSK-001", "complete", CRITERIA, &block(&main)),
    );
    fx.commit("docs(records): a stale completion");
    let l3 = fx.land(LINE_A, "task/TSK-001-third");

    fx.git(&["switch", "-q", LINE_B]);
    let synced = merge_take(&fx, LINE_A);
    let older = fx.git(&["show", &format!("{l2}:{}", path("TSK-001"))]);
    fx.write(&path("TSK-001"), &format!("{older}\n"));
    fx.git(&["add", "-A"]);
    let tree = fx.git(&["write-tree"]);
    let foreign = fx.git(&[
        "commit-tree",
        &tree,
        "-p",
        &synced,
        "-p",
        &l2,
        "-m",
        "merge: restore L2's record",
    ]);
    fx.git(&["reset", "-q", "--hard", &foreign]);
    fx.git(&["push", "-q", "origin", LINE_B]);

    // L1's finding names its reviewed commit, L3's names main.
    let l1_finding = format!("changed between the reviewed commit {reviewed} and ");
    let l3_finding = format!("changed between the reviewed commit {main} and ");
    for sides in [[&l3, &foreign], [&foreign, &l3]] {
        let merge = faithful_merge(&fx, &tree, &[&release_l1, sides[0], sides[1]]);
        let result = fx.ci("main", "HEAD", RELEASE, Some("main"));
        assert!(
            result
                .1
                .contains(&format!("release path: {}: import", &merge[..9])),
            "{}",
            result.1
        );
        blocks(&result, "L2 through B beside the newer L3", &[&l1_finding]);
    }

    let l3_tree = fx.git(&["rev-parse", &format!("{l3}^{{tree}}")]);
    let newer = faithful_merge(&fx, &l3_tree, &[&release_l1, &l3]);
    for sides in [[&l2, &foreign], [&foreign, &l2]] {
        faithful_merge(&fx, &tree, &[&newer, sides[0], sides[1]]);
        let result = fx.ci("main", "HEAD", RELEASE, Some("main"));
        blocks(&result, "the older L2 after L3", &[&l3_finding]);
    }
}

/// AC-2, AC-11 (Codex R145-R3-3): a completion made directly on the release
/// line stays bound at the head when a valid completion of the task arrives
/// through another line; only a valid completion from the task's own line
/// supersedes it.
#[test]
fn a_foreign_import_never_clears_a_direct_completion() {
    for (through, clears) in [(LINE_B, false), (LINE_A, true)] {
        let fx = Fx::new(true);
        fx.cut_release();
        fx.write("src/fix.rs", "// fix\n");
        let reviewed = fx.commit("fix: integrate");
        fx.write(
            &path("TSK-001"),
            &record("TSK-001", "complete", CRITERIA, &block(&reviewed)),
        );
        let made = fx.commit("docs(records): complete TSK-001 on the release line");
        fx.write("src/later.rs", "// later\n");
        fx.commit("fix: a later integration change");
        let stale = format!(
            "TSK-001 (completed directly on the release line at {})",
            &made[..9]
        );

        // TSK-001 completes validly on its own line; line B syncs it.
        fx.build_and_complete(LINE_A, "TSK-001", "src/one.rs");
        fx.land(LINE_A, "task/TSK-001-work");
        if through == LINE_B {
            fx.git(&["switch", "-q", LINE_B]);
            fx.merge(LINE_A);
            fx.git(&["push", "-q", "origin", LINE_B]);
        }
        fx.git(&["switch", "-q", RELEASE]);
        fx.git(&["fetch", "-q", "origin"]);
        let line = format!("origin/{through}");
        let conflicted =
            !run_git_status(&fx.root, &["merge", "-q", "--no-ff", "--no-commit", &line]);
        if conflicted {
            fx.git(&["checkout", "-q", "--theirs", "--", &path("TSK-001")]);
            fx.git(&["add", "--", &path("TSK-001")]);
        }
        let import = fx.commit("merge: import the line");
        fx.write(
            &path(HOLDER),
            &record(HOLDER, "todo", CRITERIA, &block(&import)),
        );
        passes(&fx.status_complete(HOLDER), "the holder completes");
        fx.commit("docs(records): complete the release integration");
        let result = fx.ci("main", "HEAD", RELEASE, Some("main"));
        if clears {
            passes(&result, "a valid completion from the task's own line");
            assert!(!result.1.contains(&stale), "{}", result.1);
        } else {
            blocks(
                &result,
                "a valid completion through another line",
                &[&stale],
            );
            let pushed = fx.pre_push_release();
            assert_eq!(findings(&pushed), findings(&result), "{}", pushed.1);
        }
    }
}

/// AC-2, AC-11 (Codex R145-R4-2): a completion made directly on the
/// release line is judged as it was made, not as a later foreign import
/// rewrites it. Line A lands TSK-001's valid completion; the release line
/// replaces its block with a stale one; line B takes that state and lands a
/// completion of TSK-001 reviewed at its own head; the release imports B.
/// The direct completion's finding stands, since only the task's own line
/// supersedes it.
#[test]
fn a_foreign_completion_never_replaces_a_direct_one() {
    let fx = Fx::new(false);
    fx.build_and_complete(LINE_A, "TSK-001", "src/work.rs");
    fx.land(LINE_A, "task/TSK-001-work");
    fx.cut_release();
    fx.import(LINE_A);
    let main = fx.git(&["rev-parse", "main"]);
    fx.write(
        &path("TSK-001"),
        &record("TSK-001", "complete", CRITERIA, &block(&main)),
    );
    let direct = fx.commit("docs(records): replace the completion");
    let stale = format!(
        "TSK-001 (completed directly on the release line at {}): 1 path changed between the reviewed commit",
        &direct[..9]
    );
    let before = fx.ci("main", "HEAD", RELEASE, Some("main"));
    blocks(&before, "the stale direct completion", &[&stale]);

    // Line B takes the release state and completes TSK-001 at its head.
    fx.git(&["switch", "-q", LINE_B]);
    let synced = fx.merge(RELEASE);
    fx.git(&["switch", "-q", "-C", "task/TSK-001-foreign", LINE_B]);
    fx.write(
        &path("TSK-001"),
        &record("TSK-001", "complete", CRITERIA, &block(&synced)),
    );
    fx.commit("docs(records): complete TSK-001 through line B");
    fx.land(LINE_B, "task/TSK-001-foreign");
    let import = fx.import(LINE_B);

    let after = fx.ci("main", "HEAD", RELEASE, Some("main"));
    assert!(
        after
            .1
            .contains(&format!("release path: {}: import", &import[..9])),
        "{}",
        after.1
    );
    blocks(
        &after,
        "a foreign completion after the direct one",
        &[&stale],
    );
    let pushed = fx.pre_push_release();
    assert_eq!(findings(&pushed), findings(&after), "{}", pushed.1);
    assert_eq!(pushed.0, 1, "{}", pushed.1);
}

/// AC-1, AC-6: a completion made on the release line and later brought,
/// block and all, from the task's own line is judged where the line landed
/// it; the earlier direct completion no longer stands at the head.
#[test]
fn a_completion_brought_from_its_line_replaces_a_direct_one() {
    let fx = Fx::new(true);
    fx.cut_release();
    fx.write("src/fix.rs", "// fix\n");
    let early = fx.commit("fix: integrate");
    fx.write(
        &path("TSK-001"),
        &record("TSK-001", "complete", CRITERIA, &block(&early)),
    );
    let made = fx.commit("docs(records): complete TSK-001 on the release line");
    fx.write("src/later.rs", "// later\n");
    fx.commit("fix: a later change");
    let stale = format!(
        "TSK-001 (completed directly on the release line at {})",
        &made[..9]
    );

    // The task's own line lands its completion; the release takes the
    // line's record whole.
    fx.build_and_complete(LINE_A, "TSK-001", "src/one.rs");
    fx.land(LINE_A, "task/TSK-001-work");
    fx.git(&["switch", "-q", RELEASE]);
    fx.git(&["fetch", "-q", "origin"]);
    let line = format!("origin/{LINE_A}");
    let clean = run_git_status(&fx.root, &["merge", "-q", "--no-ff", "--no-commit", &line]);
    assert!(
        !clean,
        "both sides completed TSK-001, so the merge conflicts"
    );
    fx.git(&["checkout", "-q", "--theirs", "--", &path("TSK-001")]);
    fx.git(&["add", "--", &path("TSK-001")]);
    let import = fx.commit("merge: import the line");
    fx.write(
        &path(HOLDER),
        &record(HOLDER, "todo", CRITERIA, &block(&import)),
    );
    passes(&fx.status_complete(HOLDER), "the holder completes");
    fx.commit("docs(records): complete the release integration");

    let result = fx.ci("main", "HEAD", RELEASE, Some("main"));
    passes(&result, "the brought completion replaces the direct one");
    assert!(!result.1.contains(&stale), "{}", result.1);
    assert!(
        result
            .1
            .contains(&format!("release path: {}: import", &import[..9])),
        "{}",
        result.1
    );
}

/// `git` in `dir`, returning whether it succeeded (a conflicted merge
/// fails and is resolved by the caller).
fn run_git_status(dir: &Path, args: &[&str]) -> bool {
    clean_env(&mut Command::new("git"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
        .status
        .success()
}

/// AC-2, AC-3: an import merge that adds a completion or a criteria change
/// of its own (a clean merge's evil change) is judged as a resolution.
#[test]
fn an_evil_import_merge_is_a_resolution() {
    for (what, criteria, closeout, needle) in [
        (
            "an evil completion",
            CRITERIA,
            true,
            "work.acceptance_binding",
        ),
        (
            "an evil criteria change",
            LOOSER,
            false,
            "work.criteria_frozen",
        ),
    ] {
        let fx = Fx::new(true);
        fx.build_and_complete(LINE_A, "TSK-001", "src/one.rs");
        fx.land(LINE_A, "task/TSK-001-work");
        fx.cut_release();
        let old = fx.head();
        fx.git(&["switch", "-q", RELEASE]);
        fx.git(&["fetch", "-q", "origin"]);
        fx.git(&[
            "merge",
            "-q",
            "--no-ff",
            "--no-commit",
            &format!("origin/{LINE_A}"),
        ]);
        let body = if closeout {
            block(&old)
        } else {
            "Pending.\n".to_string()
        };
        let status = if closeout { "complete" } else { "todo" };
        fx.write(
            &path("TSK-002"),
            &record("TSK-002", status, criteria, &body),
        );
        fx.git(&["add", "-A"]);
        fx.git(&["commit", "-q", "-m", "merge: import with an evil change"]);
        let result = agree(&fx, what);
        blocks(
            &result,
            what,
            &[needle, "resolves project-management/tasks/TSK-002.md"],
        );
    }
}

/// AC-2, AC-3 (Codex R2-1): the line reopens TSK-001, strengthens its
/// criterion, fixes code and completes it again; the release merge keeps the
/// old record, so the record has no first-parent diff. The judge compares
/// with the import and refuses both the stale completion and the weaker
/// criterion.
#[test]
fn a_resolution_restoring_an_older_record_is_refused() {
    let fx = Fx::new(true);
    let first = fx.build_and_complete(LINE_A, "TSK-001", "src/one.rs");
    fx.land(LINE_A, "task/TSK-001-work");
    fx.cut_release();
    fx.import(LINE_A);
    fx.git(&["push", "-q", "origin", RELEASE]);
    let old_record = record("TSK-001", "complete", CRITERIA, &block(&first));
    // On the line: reopen, strengthen, fix and complete again.
    fx.git(&["switch", "-q", "-C", "task/TSK-001-again", LINE_A]);
    fx.write("src/one.rs", "// one, fixed\n");
    let second = fx.commit("fix: the work again");
    fx.write(
        &path("TSK-001"),
        &record("TSK-001", "complete", STRONGER, &block(&second)),
    );
    fx.commit("docs(records): complete TSK-001 again");
    fx.land(LINE_A, "task/TSK-001-again");
    fx.git(&["switch", "-q", RELEASE]);
    fx.git(&["fetch", "-q", "origin"]);
    fx.git(&[
        "merge",
        "-q",
        "--no-ff",
        "--no-commit",
        &format!("origin/{LINE_A}"),
    ]);
    fx.write(&path("TSK-001"), &old_record);
    fx.git(&["add", "-A"]);
    fx.git(&[
        "commit",
        "-q",
        "-m",
        "merge: import the line, keeping the old record",
    ]);
    let diff = fx.git(&["diff", "HEAD^1", "HEAD", "--", &path("TSK-001")]);
    assert!(
        diff.is_empty(),
        "the record has no first-parent diff: {diff}"
    );
    let merge = fx.head();
    let result = agree(&fx, "restoration");
    blocks(
        &result,
        "restoration",
        &[
            "work.criteria_frozen",
            "TSK-001 changes its criteria directly on the release line (the resolution of merge",
            "work.acceptance_binding",
            &format!(
                "TSK-001 (completed directly on the release line at {}): 1 path changed between the reviewed commit {first} and ",
                &merge[..9]
            ),
        ],
    );
}

/// AC-3 (Codex R3-2, R4-1): the same records-only loosening of a criterion
/// is refused alone, as its own pushed slice with its base at the import
/// (`base=M`), inside a code-bearing range, in a merge resolution and in the
/// release task's fix pull request into the release branch. Its positives:
/// the amendment landed on a line by a planning pull request and brought,
/// and an ordinary amendment on an epic line.
#[test]
fn a_records_only_criterion_is_frozen_on_every_release_path() {
    let loosen = |fx: &Fx| {
        let current = std::fs::read_to_string(fx.root.join(path("TSK-003"))).unwrap();
        fx.write(&path("TSK-003"), &current.replace(CRITERIA, LOOSER));
    };
    let frozen = "TSK-003 changes its criteria directly on the release line";

    // Alone, pushed as its own slice with base = the import merge.
    let fx = Fx::new(true);
    fx.cut_release();
    let import = fx.import(LINE_A);
    fx.git(&["push", "-q", "origin", RELEASE]);
    loosen(&fx);
    fx.commit("docs(records): loosen a criterion");
    assert_eq!(fx.git(&["rev-parse", &format!("origin/{RELEASE}")]), import);
    let alone = agree(&fx, "base=M slice");
    blocks(
        &alone,
        "records only, base=M",
        &["work.criteria_frozen", frozen],
    );
    assert!(
        !alone.1.contains(NO_OWNER),
        "records-only needs no owner:\n{}",
        alone.1
    );

    // Inside a code-bearing range.
    fx.write("src/fix.rs", "// fix\n");
    fx.commit("fix: integrate");
    let mixed = agree(&fx, "code-bearing range");
    blocks(
        &mixed,
        "inside a code-bearing range",
        &["work.criteria_frozen", frozen],
    );

    // In the release task's fix pull request into the release branch,
    // judged as the merge it would create.
    let fx = Fx::new(true);
    fx.cut_release();
    fx.git(&["switch", "-q", "-C", "task/TSK-009-fix", RELEASE]);
    loosen(&fx);
    fx.commit("docs(records): loosen a criterion");
    let pull = fx.ci(RELEASE, "HEAD", "task/TSK-009-fix", Some(RELEASE));
    blocks(
        &pull,
        "the fix pull request",
        &["work.criteria_frozen", frozen],
    );
    assert!(
        pull.1.contains("into 'integration/release-1'"),
        "{}",
        pull.1
    );

    // In a merge resolution.
    let fx = Fx::new(true);
    fx.build_and_complete(LINE_A, "TSK-001", "src/one.rs");
    fx.land(LINE_A, "task/TSK-001-work");
    fx.cut_release();
    fx.git(&["switch", "-q", RELEASE]);
    fx.git(&["fetch", "-q", "origin"]);
    fx.git(&[
        "merge",
        "-q",
        "--no-ff",
        "--no-commit",
        &format!("origin/{LINE_A}"),
    ]);
    loosen(&fx);
    fx.git(&["add", "-A"]);
    fx.git(&["commit", "-q", "-m", "merge: import, loosening a criterion"]);
    let resolved = agree(&fx, "resolution");
    blocks(
        &resolved,
        "a merge resolution",
        &["work.criteria_frozen", frozen],
    );

    // Positive: the amendment landed on line A by a planning pull request
    // and brought by the import.
    let fx = Fx::new(true);
    fx.amend_on_line(LINE_A, "TSK-003", LOOSER);
    fx.cut_release();
    fx.import(LINE_A);
    passes(&agree(&fx, "brought amendment"), "a brought amendment");

    // Positive: an ordinary planning amendment on an epic line.
    let fx = Fx::new(true);
    fx.git(&["switch", "-q", "-C", "plan/amend", LINE_A]);
    loosen(&fx);
    fx.commit("docs(records): loosen a criterion");
    let line = fx.ci(LINE_A, "HEAD", "plan/amend", Some(LINE_A));
    passes(&line, "an ordinary amendment on an epic line");
    assert!(!line.1.contains(SCOPE_LINE), "{}", line.1);
}

// ---------------------------------------------------------------------------
// AC-4: merges that do not qualify
// ---------------------------------------------------------------------------

/// AC-4: a merge whose parent is not on a verified line's first-parent
/// chain is judged wholly as direct work: a branch that fails the epic-line
/// check, an unpushed branch, a forged merge message naming a real line, a
/// line rebased after the merge, and a side branch pushed only to the
/// release branch.
#[test]
fn a_merge_with_an_unqualified_parent_is_direct_work() {
    let direct = "is no import";

    // A line with a commit made directly on it fails the epic-line check.
    let fx = Fx::new(false);
    fx.git(&["switch", "-q", LINE_A]);
    fx.write("src/direct.rs", "// direct\n");
    fx.commit("feat: directly on the line");
    fx.git(&["push", "-q", "origin", LINE_A]);
    fx.cut_release();
    fx.import(LINE_A);
    blocks(
        &agree(&fx, "unverified line"),
        "an unverified line",
        &[direct, NO_OWNER],
    );

    // An unpushed branch, merged under a forged message naming line A.
    let fx = Fx::new(false);
    fx.git(&["switch", "-q", "-C", "local-work", LINE_A]);
    fx.write("src/local.rs", "// local\n");
    fx.commit("feat: local only");
    fx.cut_release();
    fx.git(&[
        "merge",
        "-q",
        "--no-ff",
        "-m",
        &format!("Merge branch '{LINE_A}'"),
        "local-work",
    ]);
    blocks(
        &agree(&fx, "forged"),
        "an unpushed branch under a forged message",
        &[direct, NO_OWNER],
    );

    // A line rebased after the merge: the imported tip leaves its chain.
    let fx = Fx::new(false);
    fx.build_and_complete(LINE_A, "TSK-001", "src/one.rs");
    fx.land(LINE_A, "task/TSK-001-work");
    fx.cut_release();
    fx.import(LINE_A);
    fx.git(&["switch", "-q", LINE_A]);
    fx.git(&["reset", "-q", "--hard", "main"]);
    fx.git(&["switch", "-q", "-C", "task/TSK-003-other", LINE_A]);
    fx.write("src/other.rs", "// other\n");
    fx.commit("feat: other work");
    fx.git(&["switch", "-q", LINE_A]);
    fx.merge("task/TSK-003-other");
    fx.git(&["push", "-q", "--force", "origin", LINE_A]);
    fx.git(&["switch", "-q", RELEASE]);
    blocks(
        &agree(&fx, "rebased line"),
        "a line rewritten after the merge",
        &[direct],
    );

    // A side branch pushed only as the release branch, then merged there.
    let fx = Fx::new(false);
    fx.git(&["switch", "-q", "-C", RELEASE, "main"]);
    fx.write("src/side.rs", "// side\n");
    let side = fx.commit("feat: side work");
    fx.git(&["push", "-q", "origin", RELEASE]);
    fx.git(&["reset", "-q", "--hard", "main"]);
    fx.git(&["merge", "-q", "--no-ff", "-m", "merge: side", &side]);
    let result = fx.ci("main", "HEAD", RELEASE, Some("main"));
    blocks(
        &result,
        "a side branch known only through the release ref",
        &[direct, NO_OWNER],
    );
}

/// AC-4 (Codex R2-2): a clean octopus whose second parent is verified line
/// A and whose third is an unverified branch carrying a completion and an
/// unreviewed code change is judged wholly as direct work; the verified
/// parent's qualification is not inherited.
#[test]
fn a_clean_octopus_with_an_unverified_parent_is_direct_work() {
    let fx = Fx::new(false);
    fx.build_and_complete(LINE_A, "TSK-001", "src/one.rs");
    fx.land(LINE_A, "task/TSK-001-work");
    let stale = fx.head();
    fx.git(&["switch", "-q", "-C", "untrusted", "main"]);
    fx.write(
        &path("TSK-002"),
        &record("TSK-002", "complete", CRITERIA, &block(&stale)),
    );
    fx.commit("docs(records): complete TSK-002");
    fx.write("src/untrusted.rs", "// unreviewed\n");
    fx.commit("feat: unreviewed code");
    fx.cut_release();
    fx.git(&["fetch", "-q", "origin"]);
    fx.git(&[
        "merge",
        "-q",
        "--no-ff",
        "-m",
        "merge: octopus",
        &format!("origin/{LINE_A}"),
        "untrusted",
    ]);
    assert_eq!(
        fx.git(&["show", "-s", "--format=%P", "HEAD"])
            .split(' ')
            .count(),
        3
    );
    let octopus = fx.head();
    let result = agree(&fx, "octopus");
    blocks(
        &result,
        "an octopus with an unverified parent",
        &[
            "is no import",
            NO_OWNER,
            &format!(
                "TSK-002 (completed directly on the release line at {}): 1 path changed between the reviewed commit",
                &octopus[..9]
            ),
        ],
    );
}

// ---------------------------------------------------------------------------
// AC-5: callers
// ---------------------------------------------------------------------------

/// AC-5: a new release branch is judged by its name, even when its head is
/// already published under an unrelated ref (the pushed range is then empty
/// and its pull request into main judges it); a non-fast-forward rewrite
/// keeps the scope.
#[test]
fn callers_scope_by_name() {
    let zero = "0000000000000000000000000000000000000000";

    // A new branch whose head is published as `feat/unrelated` is judged
    // by its name, on everything it adds to main, as its pull request is
    // (Codex R145-R3-1).
    let fx = Fx::new(false);
    fx.git(&["switch", "-q", "-C", "feat/unrelated", "main"]);
    fx.write("src/unrelated.rs", "// unrelated\n");
    let head = fx.commit("feat: unrelated");
    fx.git(&["push", "-q", "origin", "feat/unrelated"]);
    let hook = fx.pre_push(RELEASE, &head, zero);
    blocks(
        &hook,
        "a new release branch at a published head",
        &[SCOPE_LINE, NO_OWNER],
    );
    let pull = fx.ci("main", &head, RELEASE, Some("main"));
    blocks(&pull, "its pull request into main", &[NO_OWNER]);
    assert_eq!(findings(&pull), findings(&hook), "{}\n{}", pull.1, hook.1);

    // A non-fast-forward rewrite of the release branch.
    let fx = Fx::new(false);
    fx.cut_release();
    fx.import(LINE_A);
    fx.git(&["push", "-q", "origin", RELEASE]);
    let published = fx.head();
    fx.git(&["reset", "-q", "--hard", "main"]);
    let current = std::fs::read_to_string(fx.root.join(path("TSK-003"))).unwrap();
    fx.write(&path("TSK-003"), &current.replace(CRITERIA, LOOSER));
    let rewrite = fx.commit("docs(records): loosen a criterion");
    let hook = fx.pre_push(RELEASE, &rewrite, &published);
    blocks(&hook, "a rewrite", &["work.criteria_frozen", SCOPE_LINE]);
}

/// AC-5: a default target whose tip object is missing and cannot be
/// fetched, a destination naming a default branch it lacks, and an
/// unreachable destination each fail closed naming what is missing; an
/// empty destination uses the built-in pattern.
#[test]
fn callers_fail_closed_when_scope_cannot_be_read() {
    // The default target's tip is advertised but its object cannot be had:
    // another clone advanced main, and the destination cannot send it.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let fx = Fx::new(false);
        let parent = fx.root.parent().unwrap();
        codeflow_fixture::clone(parent, fx.origin.to_str().unwrap(), "other")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .run();
        let other = parent.join("other");
        run_git(
            &other,
            &["commit", "-q", "--allow-empty", "-m", "chore: advance main"],
        );
        run_git(&other, &["push", "-q", "origin", "main"]);
        let missing = run_git(&other, &["rev-parse", "HEAD"]);
        let object = fx
            .origin
            .join("objects")
            .join(&missing[..2])
            .join(&missing[2..]);
        std::fs::set_permissions(&object, std::fs::Permissions::from_mode(0o000)).unwrap();
        let result = fx.ci("HEAD~0", "HEAD", "feat/any", None);
        std::fs::set_permissions(&object, std::fs::Permissions::from_mode(0o444)).unwrap();
        blocks(
            &result,
            "a missing object",
            &["cannot be decided", &missing, "could not be fetched"],
        );
    }

    // The destination names a default branch it does not have.
    let fx = Fx::new(false);
    run_git(&fx.origin, &["symbolic-ref", "HEAD", "refs/heads/nope"]);
    let result = fx.ci("HEAD~0", "HEAD", "feat/any", None);
    blocks(
        &result,
        "an unresolved default target",
        &["cannot be decided", "default branch"],
    );

    // An unreachable destination.
    let fx = Fx::new(false);
    let out = clean_env(&mut Command::new(env!("CARGO_BIN_EXE_codeflow")))
        .args([
            "ci",
            "--base",
            "HEAD",
            "--head",
            "HEAD",
            "--branch",
            "feat/any",
            "--destination",
            "/nonexistent/destination.git",
        ])
        .current_dir(&fx.root)
        .output()
        .unwrap();
    blocks(
        &output(&out),
        "an unreachable destination",
        &["cannot be decided", "ls-remote"],
    );

    // A destination with no branch yet: the built-in pattern.
    let fx = Fx::new(false);
    let empty = fx.root.parent().unwrap().join("empty.git");
    run_git(
        fx.root.parent().unwrap(),
        &["init", "-q", "--bare", "-b", "main", "empty.git"],
    );
    let out = clean_env(&mut Command::new(env!("CARGO_BIN_EXE_codeflow")))
        .args([
            "ci",
            "--base",
            "main",
            "--head",
            "HEAD",
            "--branch",
            RELEASE,
            "--destination",
            empty.to_str().unwrap(),
        ])
        .current_dir(&fx.root)
        .output()
        .unwrap();
    let result = output(&out);
    passes(&result, "an empty destination");
    assert!(
        result
            .1
            .contains("built in (the destination has no default target yet)"),
        "{}",
        result.1
    );
}

// ---------------------------------------------------------------------------
// AC-7: the release-integration task
// ---------------------------------------------------------------------------

/// AC-7: a records-only direct commit needs no owner; a code commit needs
/// the release-integration task's completion inside the range bound to the
/// head: with it at the head it passes, without it or with code after it
/// it is refused, and with no task carrying the role it is refused as
/// having no owner.
#[test]
fn direct_code_belongs_to_the_release_integration_task() {
    // A records-only commit, no owner at all.
    let fx = Fx::new(false);
    fx.cut_release();
    fx.write(
        "project-management/epics/EPC-001.md",
        &epic("EPC-001").replace("An outcome.", "An outcome, restated."),
    );
    fx.commit("docs(records): restate the outcome");
    passes(&agree(&fx, "records only"), "a records-only direct commit");

    // Code with no task carrying the role.
    fx.write("src/fix.rs", "// fix\n");
    fx.commit("fix: integrate");
    blocks(&agree(&fx, "no holder"), "code with no holder", &[NO_OWNER]);

    // Code without the holder's completion.
    let fx = Fx::new(true);
    fx.cut_release();
    fx.write("src/fix.rs", "// fix\n");
    let reviewed = fx.commit("fix: integrate");
    blocks(
        &agree(&fx, "holder open"),
        "code without the completion",
        &["TSK-009 (`role: release-integration`) owns"],
    );

    // With the holder's completion at the head (through the verb).
    fx.write(
        &path(HOLDER),
        &record(HOLDER, "todo", CRITERIA, &block(&reviewed)),
    );
    passes(
        &fx.status_complete(HOLDER),
        "the holder completes at the head",
    );
    let completed = fx.commit("docs(records): complete the release integration");
    passes(
        &agree(&fx, "holder complete"),
        "code with the completion at the head",
    );

    // Code after the completion.
    fx.write("src/after.rs", "// after\n");
    fx.commit("fix: after the completion");
    let result = fx.ci("main", "HEAD", RELEASE, Some("main"));
    blocks(
        &result,
        "code after the completion",
        &[&format!(
            "TSK-009 (completed directly on the release line at {}): 1 path changed between the reviewed commit",
            &completed[..9]
        )],
    );
}

/// AC-7: the release task's fix pull request into the release branch is
/// direct work bound to its reviewed head; the final head, where the
/// owner's completion is the last change, passes into main.
#[test]
fn the_release_fix_pull_request_binds_to_its_head() {
    let fx = Fx::new(true);
    fx.build_and_complete(LINE_A, "TSK-001", "src/one.rs");
    fx.land(LINE_A, "task/TSK-001-work");
    fx.cut_release();
    fx.import(LINE_A);
    fx.git(&["push", "-q", "origin", RELEASE]);
    fx.git(&["switch", "-q", "-C", "task/TSK-009-fix", RELEASE]);
    fx.write("src/fix.rs", "// fix\n");
    let reviewed = fx.commit("fix: integrate");
    let open = fx.ci(RELEASE, "HEAD", "task/TSK-009-fix", Some(RELEASE));
    blocks(
        &open,
        "the fix pull request before the completion",
        &["TSK-009 (`role: release-integration`) owns"],
    );
    fx.write(
        &path(HOLDER),
        &record(HOLDER, "todo", CRITERIA, &block(&reviewed)),
    );
    passes(&fx.status_complete(HOLDER), "the verb on the fix branch");
    fx.commit("docs(records): complete the release integration");
    passes(
        &fx.ci(RELEASE, "HEAD", "task/TSK-009-fix", Some(RELEASE)),
        "the fix pull request",
    );
    fx.git(&["switch", "-q", RELEASE]);
    fx.merge("task/TSK-009-fix");
    let final_pr = fx.ci("main", "HEAD", RELEASE, Some("main"));
    // The merge of the fix branch lands after the completion, so the final
    // head carries it only through the merge: the completion is bound to
    // the fix pull request's head, which the merge changes nothing beyond.
    passes(&final_pr, "the final release pull request");
}

/// The release pull request's body for `task`, with every section the
/// policy asks of a code pull request into a protected branch.
fn release_body(task: &str) -> String {
    format!(
        "## Summary\nThe release.\n\n- the lines\n\nTask: {task}\n\n## Changes\n- the lines\n\n## Reviews\n- reviewed at the head\n\n## Testing\n- cargo test: 1 passed\n\n## Release impact\n- Impact: `patch`\n- Breaking: `no`\n- Rationale: the lines fix defects\n- Migration: none\n"
    )
}

/// A release on branch `release` under `extra_policy`, with two former
/// holders of the release role on main: TSK-007 completed before the range
/// and TSK-008 cancelled. Line A lands TSK-001 and plans a new task, which
/// the release brings; direct code follows, and the open holder TSK-009
/// completes at the head.
fn release_with_former_holders(extra_policy: &str, release: &str) -> Fx {
    let fx = Fx::with_policy(true, extra_policy);
    let planned = fx.head();
    let former = |id: &str, status: &str, closeout: &str| {
        task(
            id,
            None,
            "main",
            status,
            CRITERIA,
            closeout,
            "role: release-integration\n",
        )
    };
    fx.write(
        &path("TSK-007"),
        &former("TSK-007", "complete", &block(&planned)),
    );
    fx.write(
        &path("TSK-008"),
        &former(
            "TSK-008",
            "cancelled",
            "- cancelled: superseded by TSK-009\n- scope: none\n",
        ),
    );
    fx.commit("docs(records): former release holders");
    fx.git(&["push", "-q", "origin", "main"]);
    codeflow_ok(&fx, &["ids", "seed"]);
    fx.build_and_complete(LINE_A, "TSK-001", "src/one.rs");
    fx.land(LINE_A, "task/TSK-001-work");
    // Line A plans a new task, a record the release brings.
    fx.git(&["switch", "-q", "-C", "plan/more", LINE_A]);
    codeflow_ok(
        &fx,
        &[
            "task",
            "new",
            "more work",
            "--epic",
            "EPC-001",
            "--into",
            LINE_A,
        ],
    );
    fx.commit("docs(records): plan more work");
    fx.land(LINE_A, "plan/more");
    fx.git(&["switch", "-q", "-C", release, "main"]);
    fx.git(&["push", "-q", "origin", release]);
    fx.git(&["fetch", "-q", "origin"]);
    fx.git(&[
        "merge",
        "-q",
        "--no-ff",
        "-m",
        &format!("merge: import {LINE_A}"),
        &format!("origin/{LINE_A}"),
    ]);
    fx.git(&[
        "fetch",
        "-q",
        "origin",
        "codeflow/registry:refs/remotes/origin/codeflow/registry",
    ]);
    fx.write("src/fix.rs", "// fix\n");
    let reviewed = fx.commit("fix: integrate");
    fx.write(
        &path(HOLDER),
        &record(HOLDER, "todo", CRITERIA, &block(&reviewed)),
    );
    passes(&fx.status_complete(HOLDER), "the holder completes");
    fx.commit("docs(records): complete the release integration");
    fx
}

/// AC-7 (SPC-013 R-120): the release pull request names its
/// release-integration task, which completes inside the range at its head
/// while the range brings records from the lines. It is classified as the
/// release pull request, which the release checks judge, under the built-in
/// pattern and under a pattern the policy names. The same body naming
/// another task, a holder completed before the range or a cancelled holder
/// keeps the ordinary task rules.
#[test]
fn the_release_pull_request_names_its_release_integration_task() {
    for (policy, release) in [
        ("", RELEASE),
        (
            ", \"release_branch_pattern\": \"fix/release-*\"",
            "fix/release-1",
        ),
    ] {
        let fx = release_with_former_holders(policy, release);
        let pr = |task: &str| {
            fx.ci_with(
                "main",
                "HEAD",
                release,
                Some("main"),
                &["--pr-body", &release_body(task)],
            )
        };
        let owner = pr(HOLDER);
        passes(&owner, release);
        assert!(
            owner
                .1
                .contains("pull request class: release integration TSK-009 (from the Task: line)"),
            "{release}:\n{}",
            owner.1
        );
        for other in ["TSK-001", "TSK-007", "TSK-008"] {
            let result = pr(other);
            blocks(
                &result,
                &format!("{other} named on {release}"),
                &[
                    &format!("pull request class: tracked {other}"),
                    "work.stable_planning_anchor",
                    &format!("task {other} cannot start from status"),
                ],
            );
            assert!(
                !result
                    .1
                    .contains("a task PR may add only its own standalone task record"),
                "imported planning records are not this task's additions: {}",
                result.1
            );
        }
    }
}

// ---------------------------------------------------------------------------
// AC-8: full tree entries
// ---------------------------------------------------------------------------

/// AC-8 (Codex R3-1): a qualifying import that changes only a path's mode
/// or its entry type, with the same object id, is a resolution and direct
/// work; an exact entry is brought.
#[cfg(unix)]
#[test]
fn a_mode_or_type_change_in_an_import_is_a_resolution() {
    for what in ["mode", "type", "exact"] {
        let fx = Fx::new(false);
        fx.git(&["switch", "-q", "-C", "task/TSK-001-work", LINE_A]);
        fx.write("src/work.rs", "src/lib.rs");
        fx.commit("feat: add work");
        fx.land(LINE_A, "task/TSK-001-work");
        fx.cut_release();
        fx.git(&["fetch", "-q", "origin"]);
        fx.git(&[
            "merge",
            "-q",
            "--no-ff",
            "--no-commit",
            &format!("origin/{LINE_A}"),
        ]);
        match what {
            "mode" => fx.git(&["update-index", "--chmod=+x", "src/work.rs"]),
            "type" => {
                let blob = fx.git(&["rev-parse", ":src/work.rs"]);
                fx.git(&[
                    "update-index",
                    "--cacheinfo",
                    &format!("120000,{blob},src/work.rs"),
                ])
            }
            _ => String::new(),
        };
        fx.git(&["commit", "-q", "-m", "merge: import"]);
        fx.git(&["reset", "-q", "--hard", "HEAD"]);
        let entry = fx.git(&["ls-tree", "HEAD", "src/work.rs"]);
        let result = agree(&fx, what);
        if what == "exact" {
            assert!(entry.starts_with("100644"), "{entry}");
            passes(&result, "an exact entry");
        } else {
            assert!(!entry.starts_with("100644"), "{entry}");
            blocks(
                &result,
                what,
                &["resolves src/work.rs differently from the import", NO_OWNER],
            );
        }
    }
}

// ---------------------------------------------------------------------------
// AC-9: scope
// ---------------------------------------------------------------------------

/// AC-9: epic lines sharing a fork commit and a stacked line syncing from
/// its parent line keep R-52 and R-60; an unmatched branch is ordinary; a
/// configured pattern read from the default target selects `release/*` and
/// drops the built-in; an epic line pushed under a matching name gets
/// release rules.
#[test]
fn scope_comes_from_the_name_under_the_default_targets_policy() {
    // Line B cut from a commit of line A, then syncing from line A: both
    // ordinary.
    let fx = Fx::new(false);
    fx.build_and_complete(LINE_A, "TSK-001", "src/one.rs");
    fx.land(LINE_A, "task/TSK-001-work");
    fx.git(&["switch", "-q", LINE_B]);
    fx.git(&["reset", "-q", "--hard", LINE_A]);
    fx.git(&["push", "-q", "--force", "origin", LINE_B]);
    fx.build_and_complete(LINE_A, "TSK-003", "src/three.rs");
    fx.land(LINE_A, "task/TSK-003-work");
    fx.git(&["switch", "-q", LINE_B]);
    fx.merge(LINE_A);
    let sync = fx.ci("main", "HEAD", LINE_B, Some("main"));
    assert!(
        !sync.1.contains(SCOPE_LINE),
        "a stacked line is ordinary:\n{}",
        sync.1
    );
    let unmatched = fx.ci("main", "HEAD", "feat/combined", None);
    assert!(!unmatched.1.contains(SCOPE_LINE), "{}", unmatched.1);

    // A configured pattern on main.
    let fx = Fx::with_policy(false, ", \"release_branch_pattern\": \"release/*\"");
    fx.git(&["switch", "-q", "-C", "release/1", "main"]);
    fx.write("src/fix.rs", "// fix\n");
    fx.commit("fix: integrate");
    let configured = fx.ci("main", "HEAD", "release/1", None);
    blocks(
        &configured,
        "a configured pattern",
        &[NO_OWNER, "under pattern 'release/*' (main at"],
    );
    let builtin = fx.ci("main", "HEAD", RELEASE, None);
    assert!(!builtin.1.contains(SCOPE_LINE), "{}", builtin.1);

    // An epic line pushed under a matching name: its own landings are direct.
    let fx = Fx::new(false);
    fx.build_and_complete(LINE_A, "TSK-001", "src/one.rs");
    let landing = fx.land(LINE_A, "task/TSK-001-work");
    let renamed = fx.ci("main", LINE_A, RELEASE, Some("main"));
    blocks(
        &renamed,
        "an epic line under a release name",
        &[&format!("merge {} is no import", &landing[..9]), NO_OWNER],
    );
}

/// AC-9 (Codex R6-2): two successive pushes, the first editing only the
/// holder's target and role, leave the scope unchanged, and the second
/// push's criterion edit is refused.
#[test]
fn a_records_only_retarget_does_not_change_the_next_push() {
    let fx = Fx::new(true);
    fx.cut_release();
    let holder = std::fs::read_to_string(fx.root.join(path(HOLDER))).unwrap();
    fx.write(
        &path(HOLDER),
        &holder
            .replace(
                "integration_target: main",
                "integration_target: integration/other",
            )
            .replace("role: release-integration\n", ""),
    );
    let first = fx.commit("docs(records): retarget the release task");
    let one = fx.pre_push(
        RELEASE,
        &first,
        &fx.git(&["rev-parse", &format!("origin/{RELEASE}")]),
    );
    passes(&one, "the records-only retarget");
    assert!(one.1.contains(RELEASE_PUSH), "{}", one.1);
    fx.git(&["push", "-q", "origin", RELEASE]);
    let current = std::fs::read_to_string(fx.root.join(path("TSK-003"))).unwrap();
    fx.write(&path("TSK-003"), &current.replace(CRITERIA, LOOSER));
    let second = fx.commit("docs(records): loosen a criterion");
    let two = fx.pre_push(RELEASE, &second, &first);
    blocks(
        &two,
        "the second push",
        &["work.criteria_frozen", SCOPE_LINE],
    );
}

/// AC-4: a merge whose parent lies on the default target's first-parent
/// chain is an import, so syncing a fix that landed on main into the
/// release branch needs no release-integration owner; the same code from a
/// side branch is direct work.
#[test]
fn a_sync_from_the_default_target_is_an_import() {
    let fx = Fx::new(false);
    fx.cut_release();
    fx.git(&["switch", "-q", "main"]);
    fx.write("src/hotfix.rs", "// hotfix\n");
    fx.commit("fix: a hotfix on main");
    fx.git(&["push", "-q", "origin", "main"]);
    let merge = fx.import("main");
    let result = agree(&fx, "a sync from main");
    passes(&result, "a sync from the default target");
    assert!(
        result
            .1
            .contains(&format!("release path: {}: import", &merge[..9])),
        "{}",
        result.1
    );

    // Control: the same change from a branch the destination never had.
    let fx = Fx::new(false);
    fx.cut_release();
    fx.git(&["switch", "-q", "-C", "fix/local", "main"]);
    fx.write("src/hotfix.rs", "// hotfix\n");
    fx.commit("fix: a hotfix on a side branch");
    fx.git(&["switch", "-q", RELEASE]);
    fx.merge("fix/local");
    blocks(
        &agree(&fx, "a side branch"),
        "the same change from a side branch",
        &["is no import", NO_OWNER],
    );
}

/// AC-9 (Codex R6-4): before and after landing, a verified line's pull
/// request into the release branch carrying a planning amendment is
/// brought, and the release task's pull request changing a criterion is
/// frozen.
#[test]
fn an_import_is_judged_the_same_however_it_arrives() {
    let fx = Fx::new(true);
    fx.amend_on_line(LINE_A, "TSK-003", STRONGER);
    fx.cut_release();
    let before = fx.ci(RELEASE, LINE_A, LINE_A, Some(RELEASE));
    passes(&before, "the line's pull request into the release branch");
    assert!(before.1.contains(SCOPE_LINE), "{}", before.1);
    fx.import(LINE_A);
    passes(&agree(&fx, "the landed import"), "the landed import");
    fx.git(&["push", "-q", "origin", RELEASE]);

    fx.git(&["switch", "-q", "-C", "task/TSK-009-criterion", RELEASE]);
    let current = std::fs::read_to_string(fx.root.join(path("TSK-004"))).unwrap();
    fx.write(&path("TSK-004"), &current.replace(CRITERIA, LOOSER));
    fx.commit("docs(records): loosen a criterion");
    let pull = fx.ci(RELEASE, "HEAD", "task/TSK-009-criterion", Some(RELEASE));
    blocks(
        &pull,
        "the release task's pull request",
        &[
            "work.criteria_frozen",
            "TSK-004 changes its criteria directly",
        ],
    );
    fx.git(&["switch", "-q", RELEASE]);
    fx.merge("task/TSK-009-criterion");
    blocks(
        &agree(&fx, "landed"),
        "after landing",
        &[
            "work.criteria_frozen",
            "TSK-004 changes its criteria directly",
        ],
    );
}

/// AC-9: the policy check refuses a release pattern that could match the
/// default target or an epic line, and the validator refuses a second open
/// release-integration task.
#[test]
fn the_policy_and_the_validator_refuse_what_would_blur_scope() {
    for pattern in [
        "*",
        "integration/*",
        "integration/EPC-*",
        "integration/EPC-999-*",
        "main",
        "ma?n",
    ] {
        let fx = Fx::with_policy(
            false,
            &format!(", \"release_branch_pattern\": \"{pattern}\""),
        );
        let out = clean_env(&mut Command::new(env!("CARGO_BIN_EXE_codeflow")))
            .args([
                "ci", "--base", "main", "--head", "HEAD", "--branch", "feat/x",
            ])
            .current_dir(&fx.root)
            .output()
            .unwrap();
        let result = output(&out);
        assert_ne!(result.0, 0, "{pattern}: {}", result.1);
        assert!(
            result.1.contains("git.release_branch_pattern"),
            "{pattern}: {}",
            result.1
        );
    }
    let fx = Fx::new(true);
    let second = record("TSK-004", "todo", CRITERIA, "Pending.\n")
        .replace("created:", "role: release-integration\ncreated:");
    fx.write(&path("TSK-004"), &second);
    let out = clean_env(&mut Command::new(env!("CARGO_BIN_EXE_codeflow")))
        .args(["validate", "--docs"])
        .current_dir(&fx.root)
        .output()
        .unwrap();
    let result = output(&out);
    assert_ne!(result.0, 0, "{}", result.1);
    assert!(
        result
            .1
            .contains("are both open with `role: release-integration`"),
        "{}",
        result.1
    );
}

/// A release import preserves the one-PR fix's own review boundary, even
/// when its active block is identical to the previously completed task's.
#[test]
fn a_brought_one_pr_fix_is_judged_at_its_own_review() {
    for copied in [false, true] {
        let fx = Fx::new(false);
        let old = fx.build_and_complete(LINE_A, "TSK-001", "src/one.rs");
        fx.land(LINE_A, "task/TSK-001-work");
        fx.git(&["switch", "-qc", "task/TSK-001-fix", LINE_A]);
        passes(
            &verb(
                &fx,
                &[
                    "task",
                    "status",
                    "TSK-001",
                    "todo",
                    "--reason",
                    "regression",
                ],
            ),
            "reopen",
        );
        fx.commit("docs: reopen task");
        fx.write("src/one.rs", "// fixed\n");
        let fixed = fx.commit("fix: repair task");
        let archived = std::fs::read_to_string(fx.root.join(path("TSK-001"))).unwrap();
        fx.write(
            &path("TSK-001"),
            &format!(
                "{}\n{}",
                archived.replace("status: todo", "status: complete"),
                block(if copied { &old } else { &fixed })
            ),
        );
        fx.commit("docs: complete task again");
        fx.land(LINE_A, "task/TSK-001-fix");
        fx.cut_release();
        fx.import(LINE_A);
        let result = agree(&fx, "a brought one-PR fix");
        if copied {
            blocks(
                &result,
                "copied review on imported fix",
                &["work.acceptance_binding", "inside the fix range"],
            );
        } else {
            passes(&result, "new review on imported fix");
        }
    }
}

// ---------------------------------------------------------------------------
// TSK-140 AC-14, AC-15: the transition tables are a one-time bridge
// ---------------------------------------------------------------------------

/// `key`'s table naming `cutoff` for line A.
fn table(key: &str, cutoff: &str) -> String {
    format!("\n[{key}]\n\"{LINE_A}\" = \"{cutoff}\"\n")
}

/// Line A lands a completed TSK-001; `main` then writes each project config
/// in `configs` in turn; the release branch imports line A and is judged
/// through CI and pre-push. `fresh` starts main's history without project
/// config, so the first config main writes is its first, as for a project
/// initialized at 3.x. Returns the result and the commits the configs made
/// on main.
fn bridged(fresh: bool, configs: &dyn Fn(&Fx) -> Vec<String>) -> ((i32, String), Vec<String>) {
    let fx = Fx::new(false);
    if fresh {
        // Rewrite main's root without project config, and cut both lines
        // from it again.
        fx.git(&["switch", "-q", "main"]);
        fx.git(&["rm", "-q", ".codeflow/project.toml"]);
        fx.git(&["commit", "-q", "--amend", "--no-edit"]);
        for line in [LINE_A, LINE_B] {
            fx.git(&["branch", "-f", line, "main"]);
        }
        fx.git(&["push", "-q", "--force", "origin", "main", LINE_A, LINE_B]);
    }
    fx.build_and_complete(LINE_A, "TSK-001", "src/one.rs");
    fx.land(LINE_A, "task/TSK-001-work");
    let mut tips = Vec::new();
    for config in configs(&fx) {
        fx.git(&["switch", "-q", "main"]);
        fx.write(".codeflow/project.toml", &config);
        tips.push(fx.commit("chore: write the project config"));
        fx.git(&["push", "-q", "origin", "main"]);
    }
    fx.cut_release();
    fx.import(LINE_A);
    (agree(&fx, "the transition tables"), tips)
}

/// AC-14 and AC-15 for `key`: a table added with the adoption marker,
/// naming a line commit from before the rule, meets every structural
/// condition and is refused only because the cutoff is not one of
/// `CodeFlow`'s approved ones; every way of moving it or adding it outside
/// that one commit refuses every release check through pre-push and CI,
/// naming the condition and the commit.
#[allow(clippy::too_many_lines)] // One fixture per loophole of planning resolution 29.
fn the_table_is_a_one_time_bridge(key: &str) {
    let line_tip = |fx: &Fx| fx.git(&["rev-parse", LINE_A]);
    let root = |fx: &Fx| fx.git(&["rev-list", "--max-parents=0", "main"]);

    let (result, _) = bridged(false, &|fx| {
        vec![format!("{PROJECT}{MARKER}{}", table(key, &line_tip(fx)))]
    });
    blocks(
        &result,
        &format!("{key}: added with the marker"),
        &[&format!(
            "as the cutoff of {LINE_A}, which is not one of CodeFlow's approved cutoffs"
        )],
    );

    let (result, tips) = bridged(false, &|fx| {
        vec![
            format!("{PROJECT}{MARKER}{}", table(key, &line_tip(fx))),
            format!("{PROJECT}{MARKER}{}", table(key, &root(fx))),
        ]
    });
    blocks(
        &result,
        &format!("{key}: an edited entry"),
        &[
            &format!(
                "`{key}` on main added at {} is changed at {}",
                &tips[0][..9],
                &tips[1][..9]
            ),
            "every release check refuses",
        ],
    );

    let (result, tips) = bridged(false, &|fx| {
        let entry = table(key, &line_tip(fx));
        vec![
            format!("{PROJECT}{MARKER}{entry}"),
            format!("{PROJECT}{MARKER}{entry}\"{LINE_B}\" = \"{}\"\n", root(fx)),
        ]
    });
    blocks(
        &result,
        &format!("{key}: an extension"),
        &[&format!("is changed at {}", &tips[1][..9])],
    );

    let (result, tips) = bridged(false, &|fx| {
        let entry = table(key, &line_tip(fx));
        vec![
            format!("{PROJECT}{MARKER}{entry}"),
            format!("{PROJECT}{MARKER}"),
            format!("{PROJECT}{MARKER}{entry}"),
        ]
    });
    blocks(
        &result,
        &format!("{key}: removed and added again"),
        &[&format!("is removed at {}", &tips[1][..9])],
    );

    let (result, tips) = bridged(false, &|fx| {
        vec![
            format!("{PROJECT}{MARKER}"),
            format!("{PROJECT}{MARKER}{}", table(key, &line_tip(fx))),
        ]
    });
    blocks(
        &result,
        &format!("{key}: added after adoption"),
        &[&format!(
            "is added at {}, after the adoption commit {}",
            &tips[1][..9],
            &tips[0][..9]
        )],
    );

    let (result, _) = bridged(false, &|fx| {
        vec![format!("{PROJECT}{}", table(key, &line_tip(fx)))]
    });
    blocks(
        &result,
        &format!("{key}: no adoption"),
        &["never adopted `release_rules = 1`"],
    );

    let (result, _) = bridged(true, &|fx| {
        vec![format!("{PROJECT}{MARKER}{}", table(key, &line_tip(fx)))]
    });
    blocks(
        &result,
        &format!("{key}: a project initialized at 3.x"),
        &["no commit with project config without the marker precedes the adoption commit"],
    );

    let (result, _) = bridged(false, &|fx| {
        // A commit made after the rule, on a branch of line A.
        fx.git(&["switch", "-q", "-C", "chore/adopt-on-line", LINE_A]);
        fx.write(".codeflow/project.toml", &format!("{PROJECT}{MARKER}"));
        let adopted = fx.commit("chore: adopt the release rule on the line");
        vec![format!("{PROJECT}{MARKER}{}", table(key, &adopted))]
    });
    blocks(
        &result,
        &format!("{key}: a cutoff after adoption"),
        &["whose project config carries `release_rules`"],
    );

    let (result, _) = bridged(false, &|fx| {
        fx.git(&["switch", "-q", "-C", "chore/drop-config", LINE_A]);
        fx.git(&["rm", "-q", ".codeflow/project.toml"]);
        let bare = fx.commit("chore: drop the project config");
        vec![format!("{PROJECT}{MARKER}{}", table(key, &bare))]
    });
    blocks(
        &result,
        &format!("{key}: a cutoff without project config"),
        &["whose tree carries no project config"],
    );

    let (result, tips) = bridged(false, &|fx| {
        let entry = table(key, &line_tip(fx));
        vec![
            format!("{PROJECT}{MARKER}{entry}"),
            format!("{PROJECT}{entry}"),
        ]
    });
    blocks(
        &result,
        &format!("{key}: the marker removed to look pre-rule"),
        &[&format!("is removed at {} on main", &tips[1][..9])],
    );
}

#[test]
fn the_release_rule_table_is_a_one_time_bridge() {
    the_table_is_a_one_time_bridge("release_rule_baseline");
}

#[test]
fn the_records_table_is_a_one_time_bridge() {
    the_table_is_a_one_time_bridge("release_records_baseline");
}

/// AC-14: a cutoff on a line this clone has never fetched is read after
/// the judge fetches the advertised lines: every entry passes the
/// structural checks, which read line B's cutoff, before the refusal for
/// an unapproved cutoff, so it is never refused as unreadable.
#[test]
fn a_cutoff_the_clone_lacks_is_fetched_before_it_is_read() {
    for key in ["release_rule_baseline", "release_records_baseline"] {
        let fx = Fx::new(false);
        let parent = fx.root.parent().unwrap().to_path_buf();
        codeflow_fixture::clone(&parent, fx.origin.to_str().unwrap(), "other")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .run();
        let other = parent.join("other");
        // Line B lands work by a merge, as a verified epic line does.
        run_git(
            &other,
            &[
                "switch",
                "-q",
                "-c",
                "task/TSK-002-work",
                &format!("origin/{LINE_B}"),
            ],
        );
        std::fs::write(other.join("src/two.rs"), "// line B\n").unwrap();
        run_git(&other, &["add", "-A"]);
        run_git(&other, &["commit", "-q", "-m", "feat: line B work"]);
        run_git(&other, &["switch", "-q", LINE_B]);
        run_git(
            &other,
            &[
                "merge",
                "-q",
                "--no-ff",
                "-m",
                "merge: line B work",
                "task/TSK-002-work",
            ],
        );
        run_git(&other, &["push", "-q", "origin", LINE_B]);
        let unseen = run_git(&other, &["rev-parse", "HEAD"]);

        fx.build_and_complete(LINE_A, "TSK-001", "src/one.rs");
        let line_tip = fx.land(LINE_A, "task/TSK-001-work");
        fx.git(&["switch", "-q", "main"]);
        fx.write(
            ".codeflow/project.toml",
            &format!(
                "{PROJECT}{MARKER}\n[{key}]\n\"{LINE_A}\" = \"{line_tip}\"\n\"{LINE_B}\" = \"{unseen}\"\n"
            ),
        );
        fx.commit("chore: record the transition table");
        fx.git(&["push", "-q", "origin", "main"]);
        // The release imports line A from this clone: a fetch here would
        // bring line B's cutoff before the judge does.
        fx.cut_release();
        fx.merge(LINE_A);
        assert!(
            !run_git_status(
                &fx.root,
                &["cat-file", "-e", &format!("{unseen}^{{commit}}")]
            ),
            "{key}: the clone must lack line B's cutoff"
        );
        blocks(
            &fx.ci_release(),
            &format!("{key}: a cutoff on a line the clone never fetched"),
            &[&unapproved(key, LINE_A, &line_tip)],
        );
    }
}

/// AC-14, AC-15: a cutoff off its line's first-parent chain refuses every
/// release check although no finding uses it: line A's entry names a topic
/// that never landed, and the release brings only a normally completed
/// task, for each table.
#[test]
fn an_unused_cutoff_off_its_line_refuses() {
    for key in ["release_rule_baseline", "release_records_baseline"] {
        let fx = Fx::new(false);
        fx.build_and_complete(LINE_A, "TSK-001", "src/one.rs");
        fx.land(LINE_A, "task/TSK-001-work");
        fx.git(&["switch", "-q", "-C", "chore/unlanded-cutoff", LINE_A]);
        fx.write(
            "docs/plan/topic.md",
            "A topic that never lands on the line.\n",
        );
        let cutoff = fx.commit("docs: unlanded topic");
        fx.git(&["switch", "-q", "main"]);
        fx.write(
            ".codeflow/project.toml",
            &format!("{PROJECT}{MARKER}{}", table(key, &cutoff)),
        );
        fx.commit("chore: record an off-chain cutoff");
        fx.git(&["push", "-q", "origin", "main"]);
        fx.cut_release();
        fx.import(LINE_A);
        blocks(
            &agree(&fx, "an unused off-chain cutoff"),
            &format!("{key}: an unused off-chain cutoff"),
            &[
                &format!(
                    "`{key}` on main names {} as the cutoff of {LINE_A}, but {LINE_A}'s cutoff {} is not on its first-parent chain",
                    &cutoff[..9],
                    &cutoff[..9]
                ),
                "every release check refuses",
            ],
        );
    }
}

/// Rebuild `fx`'s main as a consuming project's: a new root commit with
/// main's tree and `config` as its project config (none when empty), both
/// lines cut from it again, all published.
fn as_consumer(fx: &Fx, config: &str) {
    fx.git(&["switch", "-q", "--orphan", "consumer"]);
    fx.git(&["checkout", "-q", "main", "--", "."]);
    if config.is_empty() {
        fx.git(&["rm", "-q", "-f", ".codeflow/project.toml"]);
    } else {
        fx.write(".codeflow/project.toml", config);
    }
    fx.commit("chore: plan the consumer's work");
    fx.git(&["branch", "-f", "main", "consumer"]);
    fx.git(&["switch", "-q", "main"]);
    for line in [LINE_A, LINE_B] {
        fx.git(&["branch", "-f", line, "main"]);
    }
    fx.git(&["push", "-q", "--force", "origin", "main", LINE_A, LINE_B]);
}

/// AC-14 (operator ruling, 2026-09-28): no consuming project can use a
/// table. A 2.x project that upgrades and a project initialized at 3.x,
/// each with a root of its own, and a fork that keeps `CodeFlow`'s root
/// commit (Codex round 5) each add a table with the marker in one commit,
/// naming a legacy completion as its line's cutoff; every release check
/// refuses and no legacy notice is given, for each table.
#[test]
fn a_consuming_project_never_uses_a_table() {
    for key in ["release_rule_baseline", "release_records_baseline"] {
        for (what, config) in [
            (
                "an upgraded 2.x project",
                Some(PROJECT.replace("3.0.0", "2.0.0")),
            ),
            ("a project initialized at 3.x", Some(String::new())),
            ("a fork keeping CodeFlow's root", None),
        ] {
            let fx = Fx::new(false);
            if let Some(config) = &config {
                as_consumer(&fx, config);
            }
            let landing = land_legacy_completion(&fx, "chore/consumer-legacy");
            fx.git(&["switch", "-q", "main"]);
            fx.write(
                ".codeflow/project.toml",
                &format!("{PROJECT}{MARKER}{}", table(key, &landing)),
            );
            fx.commit("chore: record the transition table");
            fx.git(&["push", "-q", "origin", "main"]);
            fx.cut_release();
            fx.import(LINE_A);
            let result = agree(&fx, what);
            let why = if what.contains("3.x") {
                "no commit with project config without the marker precedes the adoption commit"
                    .to_string()
            } else {
                unapproved(key, LINE_A, &landing)
            };
            blocks(&result, &format!("{key}: {what}"), &[&why]);
            assert!(
                !result.1.contains("legacy record") && !result.1.contains("legacy criteria"),
                "{key}: {what}: no relief:\n{}",
                result.1
            );
        }
    }
}

// ---------------------------------------------------------------------------
// TSK-140 AC-11 to AC-13: brought records judged where they were introduced
// ---------------------------------------------------------------------------

const SPEC: &str = "project-management/specs/SPC-001.md";
/// A standalone task on main, completed before the migration: no block.
const LEGACY: &str = "TSK-007";

fn spec(status: &str) -> String {
    format!(
        "---\nid: SPC-001\ntitle: \"a contract\"\nstatus: {status}\nopen_questions: []\ncreated: 2026-09-26\n---\n\n# SPC-001: a contract\n\n## Summary\n\nA contract.\n\n## Acceptance Criteria\n\n- AC-1 When used, the contract shall hold.\n"
    )
}

/// A fixture whose main, before either line moves, also holds a draft
/// SPC-001 and TSK-007 completed without an acceptance block.
fn records_fixture() -> Fx {
    let fx = Fx::new(false);
    fx.git(&["switch", "-q", "main"]);
    fx.write(SPEC, &spec("draft"));
    fx.write(
        &path(LEGACY),
        &record(
            LEGACY,
            "complete",
            CRITERIA,
            "Completed before the migration.\n",
        ),
    );
    fx.commit("docs(records): a draft contract and a legacy task");
    for line in [LINE_A, LINE_B] {
        fx.git(&["branch", "-f", line, "main"]);
    }
    fx.git(&["push", "-q", "--force", "origin", "main", LINE_A, LINE_B]);
    fx
}

/// Land a branch cut from `line` that writes `files` (path, content);
/// returns the landing merge.
fn land_files(fx: &Fx, line: &str, branch: &str, files: &[(&str, String)]) -> String {
    fx.git(&["switch", "-q", "-C", branch, line]);
    for (file, content) in files {
        fx.write(file, content);
    }
    fx.commit("chore: change the line");
    fx.land(line, branch)
}

/// The records rule's findings of one run.
fn records_blocked(result: &(i32, String)) -> bool {
    result.1.contains("work.records")
}

/// AC-11: a spec approval brought from a line where a planning-only pull
/// request landed it is judged at that landing, not refused because the
/// release range also brings code; an approval landed with code, or made
/// directly in a range with code, is still refused.
#[test]
fn a_brought_spec_approval_is_judged_where_it_landed() {
    let bring = |approve: &dyn Fn(&Fx)| {
        let fx = records_fixture();
        fx.build_and_complete(LINE_A, "TSK-001", "src/one.rs");
        fx.land(LINE_A, "task/TSK-001-work");
        approve(&fx);
        fx.cut_release();
        fx.import(LINE_A);
        fx
    };

    let fx = bring(&|fx| {
        land_files(fx, LINE_A, "plan/approve", &[(SPEC, spec("approved"))]);
    });
    let result = agree(&fx, "a planning-only approval");
    passes(&result, "an approval landed by a planning pull request");
    assert!(!records_blocked(&result), "{}", result.1);

    let fx = bring(&|fx| {
        let landing = land_files(
            fx,
            LINE_A,
            "task/TSK-003-approve",
            &[
                (SPEC, spec("approved")),
                ("src/three.rs", "// three\n".into()),
            ],
        );
        fx.write("landing", &landing);
    });
    let landing = std::fs::read_to_string(fx.root.join("landing")).unwrap();
    blocks(
        &agree(&fx, "an approval landed with code"),
        "an approval landed with code",
        &[
            "work.records",
            &format!("SPC-001 became approved on its line at {}", &landing[..9]),
            "src/three.rs",
        ],
    );

    // A brought approval that the release line then edits directly is
    // judged over the whole range.
    let fx = bring(&|fx| {
        land_files(fx, LINE_A, "plan/approve", &[(SPEC, spec("approved"))]);
    });
    fx.write(
        SPEC,
        &spec("approved").replace("A contract.", "An edited contract."),
    );
    fx.commit("docs(records): edit the contract on the release line");
    blocks(
        &agree(&fx, "a brought approval edited directly"),
        "a brought approval the release line also changes",
        &[
            "work.records",
            "a spec becomes approved only in a planning-only change",
        ],
    );

    let fx = bring(&|_| {});
    fx.write(SPEC, &spec("approved"));
    fx.commit("docs(records): approve the contract on the release line");
    blocks(
        &agree(&fx, "a direct approval"),
        "an approval made directly in a range with code",
        &[
            "work.records",
            "a spec becomes approved only in a planning-only change",
        ],
    );
}

/// Run `codeflow` with `args` in the checkout; it must succeed.
fn codeflow_ok(fx: &Fx, args: &[&str]) {
    let out = clean_env(&mut Command::new(env!("CARGO_BIN_EXE_codeflow")))
        .args(args)
        .current_dir(&fx.root)
        .output()
        .unwrap();
    let (code, text) = output(&out);
    assert_eq!(code, 0, "codeflow {args:?}:\n{text}");
}

/// Copy the registry's uids into the checked-out records, the way a line
/// lands its backfill, and edit TSK-007's Closeout too when `closeout`.
fn backfill(fx: &Fx, closeout: Option<&str>) {
    codeflow_ok(fx, &["ids", "backfill"]);
    if let Some(closeout) = closeout {
        let legacy = std::fs::read_to_string(fx.root.join(path(LEGACY))).unwrap();
        fx.write(
            &path(LEGACY),
            &legacy.replace("Completed before the migration.\n", closeout),
        );
    }
}

/// AC-12: a record whose only change is a `uid` backfill landed on a
/// verified line is not re-judged under the current record rules; a
/// backfill with another change, and a `uid` added directly on the release
/// line, are judged in full.
#[test]
fn a_brought_uid_backfill_is_not_judged_again() {
    let bring = |closeout: Option<&str>, on_line: bool| {
        let fx = records_fixture();
        // A maintainer seeds the shared registry once (TSK-101).
        codeflow_ok(&fx, &["ids", "seed"]);
        fx.build_and_complete(LINE_A, "TSK-001", "src/one.rs");
        fx.land(LINE_A, "task/TSK-001-work");
        if on_line {
            fx.git(&["switch", "-q", "-C", "chore/backfill", LINE_A]);
            backfill(&fx, closeout);
            fx.commit("chore(records): backfill the uids");
            fx.land(LINE_A, "chore/backfill");
        }
        fx.cut_release();
        fx.import(LINE_A);
        if !on_line {
            backfill(&fx, closeout);
            fx.commit("chore(records): backfill the uids on the release line");
        }
        fx.git(&[
            "fetch",
            "-q",
            "origin",
            "codeflow/registry:refs/remotes/origin/codeflow/registry",
        ]);
        fx
    };

    let fx = bring(None, true);
    let result = agree(&fx, "a brought backfill");
    passes(&result, "a uid backfill landed on the line");
    assert!(!records_blocked(&result), "{}", result.1);

    let fx = bring(Some("Completed before the migration, amended.\n"), true);
    blocks(
        &agree(&fx, "a backfill with another change"),
        "a backfill that also changes the Closeout",
        &[
            "work.records",
            "a complete record needs an acceptance block",
        ],
    );

    let fx = bring(None, false);
    blocks(
        &agree(&fx, "a direct uid"),
        "a uid added directly on the release line",
        &[
            "work.records",
            "a complete record needs an acceptance block",
        ],
    );
}

/// Record `entries` as the records cutoffs on main with the adoption
/// marker, and publish main.
fn record_records_cutoffs(fx: &Fx, entries: &str) -> String {
    fx.git(&["switch", "-q", "main"]);
    fx.write(
        ".codeflow/project.toml",
        &format!("{PROJECT}{MARKER}\n[release_records_baseline]\n{entries}"),
    );
    let tip = fx.commit("chore: record the records cutoffs");
    fx.git(&["push", "-q", "origin", "main"]);
    tip
}

/// TSK-003 completed on line A without an acceptance block, as a line did
/// before the migration; returns the landing.
fn land_legacy_completion(fx: &Fx, branch: &str) -> String {
    land_files(
        fx,
        LINE_A,
        branch,
        &[(
            &path("TSK-003"),
            record(
                "TSK-003",
                "complete",
                CRITERIA,
                "Completed before the migration.\n",
            ),
        )],
    )
}

/// AC-13, AC-14: a brought complete task without an acceptance block gets
/// no relief from a records cutoff the shipped judge does not approve, in a
/// fork that keeps `CodeFlow`'s root commit as every fixture here does: CI
/// and pre-push refuse it, naming the table and the record, and give no
/// legacy notice. A cutoff under another line, off the line's chain, or
/// malformed refuses as well. No block is written. The relief under an
/// approved cutoff is tested in `release_line_tests.rs`.
#[test]
fn a_legacy_record_gets_no_relief_from_an_unapproved_records_cutoff() {
    let fx = Fx::new(false);
    let landing = land_legacy_completion(&fx, "chore/legacy");
    record_records_cutoffs(&fx, &format!("\"{LINE_A}\" = \"{landing}\"\n"));
    fx.cut_release();
    fx.import(LINE_A);
    let result = agree(&fx, "a fork's records table");
    blocks(
        &result,
        "a fork's records table",
        &[
            &unapproved("release_records_baseline", LINE_A, &landing),
            "work.records",
            "cannot read the record range",
        ],
    );
    assert!(!result.1.contains("legacy record"), "{}", result.1);
    let written = std::fs::read_to_string(fx.root.join(path("TSK-003"))).unwrap();
    assert!(!written.contains("acceptance:"), "no block is written");

    let refused = |fx: &Fx, what: &str| {
        // AC-10: an unapproved cutoff refuses before any ordinary-range
        // acceptance judgment; it must not select a default cutoff or relief.
        let result = agree(fx, what);
        blocks(
            &result,
            what,
            &[
                "work.records",
                "release_records_baseline",
                "cannot read the record range",
            ],
        );
        assert!(!result.1.contains("legacy record"), "{}", result.1);
        let written = std::fs::read_to_string(fx.root.join(path("TSK-003"))).unwrap();
        assert!(!written.contains("acceptance:"), "no block is written");
    };

    // Another line's cutoff.
    let fx = Fx::new(false);
    let landing = land_legacy_completion(&fx, "chore/legacy");
    record_records_cutoffs(&fx, &format!("\"{LINE_B}\" = \"{landing}\"\n"));
    fx.cut_release();
    fx.import(LINE_A);
    refused(&fx, "a cutoff recorded for another line");

    // A cutoff off the line's chain: line B's sync of line A.
    let fx = Fx::new(false);
    land_legacy_completion(&fx, "chore/legacy");
    fx.git(&["switch", "-q", LINE_B]);
    let sync = fx.merge(LINE_A);
    fx.git(&["push", "-q", "origin", LINE_B]);
    record_records_cutoffs(&fx, &format!("\"{LINE_A}\" = \"{sync}\"\n"));
    fx.cut_release();
    fx.import(LINE_A);
    refused(&fx, "a cutoff off the line's chain");

    // A malformed entry fails closed.
    let fx = Fx::new(false);
    land_legacy_completion(&fx, "chore/legacy");
    record_records_cutoffs(&fx, &format!("\"{LINE_A}\" = \"abc123\"\n"));
    fx.cut_release();
    fx.import(LINE_A);
    blocks(
        &agree(&fx, "a malformed records cutoff"),
        "a malformed entry",
        &["release_records_baseline entry for", "full 40-character"],
    );
}

/// The release-state workflow only reads: it never holds a write token.
/// TSK-310 retired the one workflow that wrote to a release branch.
#[test]
fn the_release_state_workflow_stays_read_only() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let read_workflow =
        std::fs::read_to_string(root.join(".github/workflows/codeflow-release.yml")).unwrap();
    assert!(read_workflow.contains("github.event_name == 'push'"));
    assert!(!read_workflow.contains("contents: write"));
}

#[test]
fn an_own_task_amendment_landed_by_its_reviewed_pr_is_accepted() {
    for criteria in [CRITERIA, STRONGER] {
        let fx = Fx::new(false);
        fx.git(&["switch", "-q", "-C", "task/TSK-001-work", LINE_A]);
        fx.write(
            &path("TSK-001"),
            &record("TSK-001", "todo", criteria, "Pending.\n"),
        );
        fx.write("src/one.rs", "// reviewed implementation\n");
        let reviewed = fx.commit("feat: build reviewed work");
        fx.write(
            &path("TSK-001"),
            &record("TSK-001", "complete", criteria, &block(&reviewed)),
        );
        fx.commit("docs(records): complete task");
        let out = clean_env(&mut Command::new(env!("CARGO_BIN_EXE_codeflow")))
            .args([
                "ci",
                "--base",
                LINE_A,
                "--head",
                "HEAD",
                "--branch",
                "task/TSK-001-work",
                "--into",
                LINE_A,
                "--pr-body",
                &with_reviews(
                    &fx.root,
                    "HEAD",
                    "## Summary\nA change.\n\n- one change\n\nTask: TSK-001\n\n## Changes\n- one\n\n## Testing\n- test\n",
                ),
            ])
            .current_dir(&fx.root)
            .output()
            .unwrap();
        passes(&output(&out), "the task PR");
        fx.land(LINE_A, "task/TSK-001-work");
        fx.cut_release();
        fx.import(LINE_A);
        let result = agree(&fx, "reviewed own-task amendment");
        passes(&result, "a reviewed own-task amendment brought to release");
        if criteria == STRONGER {
            assert!(
                result.1.contains("own-task amendment: TSK-001"),
                "{}",
                result.1
            );
        }
    }
}

/// Negative twin of the own-task amendment: the task's own branch changes
/// its criteria with code but never completes, so the landing is not a
/// reviewed pull request of that record and stays frozen.
#[test]
fn an_own_task_criteria_change_landed_without_completion_is_frozen() {
    let fx = Fx::new(false);
    fx.cut_release();
    fx.git(&["switch", "-q", "-C", "task/TSK-001-work", LINE_A]);
    fx.write(
        &path("TSK-001"),
        &record("TSK-001", "todo", STRONGER, "Pending.\n"),
    );
    fx.write("src/one.rs", "// unreviewed implementation\n");
    fx.commit("feat: code and a stronger criterion");
    let landing = fx.land(LINE_A, "task/TSK-001-work");
    fx.import(LINE_A);
    let result = agree(&fx, "own criteria landed without completion");
    blocks(
        &result,
        "own criteria landed without completion",
        &[
            "work.criteria_frozen",
            &format!(
                "TSK-001 changes its criteria on its line at {}",
                &landing[..9]
            ),
            "the task's own reviewed pull request",
        ],
    );
}

/// A line judged for its pull request to main (TSK-184 AC-4): tasks land
/// by merges only, and a product commit made directly on the line is
/// refused, since the line is then no epic line and the completions are
/// judged at its head, where the unreviewed file shows.
#[test]
fn a_direct_product_commit_on_a_line_is_refused_into_main() {
    let fx = Fx::new(false);
    fx.build_and_complete(LINE_A, "TSK-001", "src/one.rs");
    fx.land(LINE_A, "task/TSK-001-work");
    fx.build_and_complete(LINE_A, "TSK-002", "src/two.rs");
    fx.land(LINE_A, "task/TSK-002-work");
    let line_to_main = |what: &str| {
        let out = clean_env(&mut Command::new(env!("CARGO_BIN_EXE_codeflow")))
            .args([
                "ci", "--base", "main", "--head", "HEAD", "--branch", LINE_A, "--into", "main",
            ])
            .current_dir(&fx.root)
            .output()
            .unwrap();
        let result = output(&out);
        println!("{what}:\n{}", result.1);
        result
    };
    passes(
        &line_to_main("merges only"),
        "a line built from landings only",
    );
    fx.write("src/direct.rs", "// never reviewed\n");
    fx.commit("feat: direct product change");
    blocks(
        &line_to_main("direct product change"),
        "a direct product change on the line",
        &["work.acceptance_binding", "also changes src/direct.rs"],
    );
}

/// One approving Reviews row for the whole unit at each commit an acceptance
/// block at `rev` binds (issue 121), or `fallback` when none is bound.
fn review_rows(root: &Path, rev: &str, fallback: &str) -> String {
    let out = std::process::Command::new("git")
        .args([
            "grep",
            "-h",
            "-o",
            "-E",
            "reviewed: [0-9a-f]{40}",
            rev,
            "--",
            "project-management",
        ])
        .current_dir(root)
        .output()
        .unwrap();
    let rows: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| line.split_whitespace().last())
        .map(|sha| format!("| Reviewer | whole unit at {sha} | approved |"))
        .collect();
    if rows.is_empty() {
        fallback.to_string()
    } else {
        rows.join("\n")
    }
}

/// `body` with a Reviews section approving each bound commit at `rev`,
/// unless it already has one or nothing is bound.
fn with_reviews(root: &Path, rev: &str, body: &str) -> String {
    let rows = review_rows(root, rev, "");
    if rows.is_empty() || body.contains("## Reviews") {
        body.to_string()
    } else {
        format!("{body}\n\n## Reviews\n\n| Reviewer | Scope | Verdict |\n|---|---|---|\n{rows}\n")
    }
}

// ---------------------------------------------------------------------------
// TSK-1267: destination lookup on a private repository
// ---------------------------------------------------------------------------

/// The header blocks a private origin received, one per request.
type Requests = std::sync::Arc<std::sync::Mutex<Vec<String>>>;

/// A private repository's HTTP endpoint: every request is answered `401`,
/// as GitHub answers a run whose checkout kept no credential
/// (`persist-credentials: false`). Returns its URL and every request's
/// complete header block, read up to the blank line that ends it; the
/// server lives as long as the test process.
fn private_origin() -> (String, Requests) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let requests = Requests::default();
    let seen = requests.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut head = Vec::new();
            let mut byte = [0_u8; 1];
            while !head.ends_with(b"\r\n\r\n") {
                match std::io::Read::read(&mut stream, &mut byte) {
                    Ok(1) => head.push(byte[0]),
                    _ => break,
                }
            }
            seen.lock()
                .unwrap()
                .push(String::from_utf8_lossy(&head).into_owned());
            let _ = stream.write_all(
                b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"private\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
        }
    });
    (
        format!("http://127.0.0.1:{port}/owner/private.git"),
        requests,
    )
}

/// Every header name in `requests`, lowercased.
fn header_names(requests: &Requests) -> Vec<String> {
    requests
        .lock()
        .unwrap()
        .iter()
        .flat_map(|head| {
            head.lines()
                .skip(1)
                .filter_map(|line| line.split_once(':'))
                .map(|(name, _)| name.trim().to_ascii_lowercase())
                .collect::<Vec<_>>()
        })
        .collect()
}

/// A GitHub event file naming `default` as the repository's default branch.
fn event_file(fx: &Fx, default: &str) -> PathBuf {
    let path = fx.root.parent().unwrap().join("event.json");
    std::fs::write(
        &path,
        format!("{{\"repository\": {{\"default_branch\": \"{default}\"}}}}"),
    )
    .unwrap();
    path
}

impl Fx {
    /// The fixture as a hosted checkout of a private repository sees it:
    /// every branch fetched into `refs/remotes/origin/*` (fetch-depth: 0),
    /// then `origin` pointed at an endpoint that refuses without a
    /// credential. Returns what that endpoint receives.
    fn make_private(&self) -> Requests {
        self.git(&["fetch", "-q", "origin"]);
        let (url, requests) = private_origin();
        self.git(&["remote", "set-url", "origin", &url]);
        requests
    }

    /// `codeflow ci` with `origin` as the destination (no `--destination`),
    /// under GitHub Actions values a caller sets (`event`, and the event
    /// file at `event_path`), with the git config environment set as an
    /// adopter's masked-header workaround sets it, which the judging git
    /// scrubs.
    fn ci_hosted(&self, event: &str, event_path: &Path, args: &[&str]) -> (i32, String) {
        let out = clean_env(&mut Command::new(env!("CARGO_BIN_EXE_codeflow")))
            .arg("ci")
            .args(args)
            .env("GITHUB_ACTIONS", "true")
            .env("GITHUB_EVENT_NAME", event)
            .env("GITHUB_EVENT_PATH", event_path)
            .env("CODEFLOW_PR_BODY", HOSTED_BODY)
            .env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", "http.extraHeader")
            .env("GIT_CONFIG_VALUE_0", "AUTHORIZATION: basic eDp5")
            .current_dir(&self.root)
            .output()
            .unwrap();
        output(&out)
    }

    /// A task branch on line A carrying a code change; returns its head.
    fn task_on_line(&self) -> String {
        self.git(&["switch", "-q", "-C", "task/TSK-001-work", LINE_A]);
        self.write("src/one.rs", "// TSK-001\n");
        self.commit("feat: build the work")
    }
}

/// The pull request body the managed workflow hands over.
const HOSTED_BODY: &str = "## Summary\nA change.\n\n- one change\n\nTask: TSK-001\n\n## Changes\n- one\n\n## Testing\n- test\n";

/// The scope-neutral fix a credential refusal names.
const NEEDS_CREDENTIAL: &str = "The destination requires a credential this run does not have. Codeflow needs its default branch and policy to determine release scope. Give the job read access to the destination.";

/// Asserts a run asked the private destination, sent it no credential and
/// refused naming the fix (TSK-1267 AC-2, AC-4).
fn refuses_for_the_credential(result: &(i32, String), requests: &Requests) {
    assert_ne!(result.0, 0, "{}", result.1);
    assert!(
        !requests.lock().unwrap().is_empty(),
        "the destination was never asked:\n{}",
        result.1
    );
    assert!(
        !header_names(requests)
            .iter()
            .any(|name| name == "authorization"),
        "a credential reached the destination: {:?}",
        requests.lock().unwrap()
    );
    for needle in ["remote authentication failed", NEEDS_CREDENTIAL] {
        assert!(
            result.1.contains(needle),
            "missing {needle:?}:\n{}",
            result.1
        );
    }
}

/// TSK-1267 AC-2 and AC-4: on a private repository whose checkout kept no
/// credential, with an `Authorization` header injected through the git
/// config environment, the release-scope lookup asks the destination
/// without that header and refuses with an error that names the fix.
#[test]
fn a_private_repository_lookup_refuses_and_names_the_credential() {
    let fx = Fx::new(false);
    let head = fx.task_on_line();
    let requests = fx.make_private();
    let event = event_file(&fx, "main");
    let base = fx.git(&["rev-parse", LINE_A]);
    let result = fx.ci_hosted(
        "pull_request_target",
        &event,
        &[
            "--base",
            &base,
            "--head",
            &head,
            "--branch",
            "task/TSK-001-work",
            "--into",
            LINE_A,
        ],
    );
    println!("{}", result.1);
    refuses_for_the_credential(&result, &requests);
}

/// TSK-1267 F1: GitHub Actions values are set by whoever runs `codeflow
/// ci`, so a forged `pull_request_target` event naming the caller's own
/// release branch as the default never excludes that branch from release
/// scope or skips the destination.
#[test]
fn a_forged_event_cannot_exclude_a_release_branch_from_release_scope() {
    let fx = Fx::new(false);
    fx.cut_release();
    fx.write("src/release.rs", "// release\n");
    let head = fx.commit("feat: release work");
    let requests = fx.make_private();
    let event = event_file(&fx, RELEASE);
    let base = fx.git(&["rev-parse", "main"]);
    let result = fx.ci_hosted(
        "pull_request_target",
        &event,
        &[
            "--base", &base, "--head", &head, "--branch", RELEASE, "--into", "main",
        ],
    );
    println!("{}", result.1);
    refuses_for_the_credential(&result, &requests);
}

/// TSK-1267 F1: the removed `--default-branch` flag is not accepted.
#[test]
fn the_removed_default_branch_flag_is_rejected() {
    let fx = Fx::new(false);
    let out = clean_env(&mut Command::new(env!("CARGO_BIN_EXE_codeflow")))
        .args(["ci", "--default-branch", "main"])
        .current_dir(&fx.root)
        .output()
        .unwrap();
    let result = output(&out);
    assert_eq!(result.0, 2, "{}", result.1);
    assert!(result.1.contains("--default-branch"), "{}", result.1);
}

// ---------------------------------------------------------------------------
// TSK-1252: the destination lookup with the run's read-only token
// ---------------------------------------------------------------------------

/// The fake run token the fixtures use; never a real credential.
const FAKE_TOKEN: &str = "ghs_fixtureRunToken0123456789abcdef";

/// The `Authorization` value git sends for `token`, as GitHub expects it.
fn basic_for(token: &str) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes = format!("x-access-token:{token}").into_bytes();
    let mut encoded = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0_u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                encoded.push(char::from(TABLE[(n >> (18 - 6 * i)) as usize & 63]));
            } else {
                encoded.push('=');
            }
        }
    }
    format!("basic {encoded}")
}

/// How a token-protected fixture origin answers.
#[derive(Clone)]
enum Origin {
    /// Serves the repository to a request carrying the token, else `401`.
    Requires(String),
    /// Knows the token but grants it no read access: `404`, as GitHub
    /// answers a token without access to a private repository.
    NoAccess(String),
    /// Redirects every request to another base URL.
    RedirectTo(String),
}

/// One HTTP request's header block and body, read from `stream`.
fn read_request(stream: &mut std::net::TcpStream) -> Option<(String, Vec<u8>)> {
    use std::io::Read as _;
    let mut head = Vec::new();
    let mut byte = [0_u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        match stream.read(&mut byte) {
            Ok(1) => head.push(byte[0]),
            _ => return None,
        }
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    let header = |name: &str| {
        head.lines().skip(1).find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.trim()
                .eq_ignore_ascii_case(name)
                .then(|| value.trim().to_string())
        })
    };
    let mut body = Vec::new();
    if let Some(length) = header("content-length").and_then(|n| n.parse::<usize>().ok()) {
        body.resize(length, 0);
        stream.read_exact(&mut body).ok()?;
    } else if header("transfer-encoding").is_some_and(|v| v.eq_ignore_ascii_case("chunked")) {
        loop {
            let mut line = Vec::new();
            while !line.ends_with(b"\r\n") {
                stream.read_exact(&mut byte).ok()?;
                line.push(byte[0]);
            }
            let size =
                usize::from_str_radix(String::from_utf8_lossy(&line).trim().split(';').next()?, 16)
                    .ok()?;
            let mut chunk = vec![0; size + 2];
            stream.read_exact(&mut chunk).ok()?;
            if size == 0 {
                break;
            }
            body.extend_from_slice(&chunk[..size]);
        }
    }
    Some((head, body))
}

/// An HTTP endpoint that records every request's header block and answers
/// as `mode` says; a served request runs `git http-backend` on `bare`.
/// Returns its base URL (`http://127.0.0.1:<port>`).
fn http_origin(bare: &Path, mode: Origin, requests: Requests) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let bare = bare.to_path_buf();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let Some((head, body)) = read_request(&mut stream) else {
                continue;
            };
            requests.lock().unwrap().push(head.clone());
            let header = |name: &str| {
                head.lines().skip(1).find_map(|line| {
                    let (key, value) = line.split_once(':')?;
                    key.trim()
                        .eq_ignore_ascii_case(name)
                        .then(|| value.trim().to_string())
                })
            };
            let mut first = head.lines().next().unwrap_or_default().split(' ');
            let method = first.next().unwrap_or_default().to_string();
            let target = first.next().unwrap_or_default().to_string();
            let authorized = |token: &str| {
                header("authorization")
                    .is_some_and(|value| value.eq_ignore_ascii_case(&basic_for(token)))
            };
            let refuse = |stream: &mut std::net::TcpStream, status: &str| {
                let _ = stream.write_all(
                    format!("HTTP/1.1 {status}\r\nWWW-Authenticate: Basic realm=\"private\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes(),
                );
            };
            match &mode {
                Origin::RedirectTo(elsewhere) => {
                    let _ = stream.write_all(
                        format!("HTTP/1.1 302 Found\r\nLocation: {elsewhere}{target}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes(),
                    );
                    continue;
                }
                Origin::Requires(token) if !authorized(token) => {
                    refuse(&mut stream, "401 Unauthorized");
                    continue;
                }
                Origin::NoAccess(token) => {
                    if authorized(token) {
                        let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    } else {
                        refuse(&mut stream, "401 Unauthorized");
                    }
                    continue;
                }
                Origin::Requires(_) => {}
            }
            serve_backend(&mut stream, &bare, &method, &target, &header, &body);
        }
    });
    format!("http://127.0.0.1:{port}")
}

/// Answer one request by running `git http-backend` on `bare` as CGI.
fn serve_backend(
    stream: &mut std::net::TcpStream,
    bare: &Path,
    method: &str,
    target: &str,
    header: &dyn Fn(&str) -> Option<String>,
    body: &[u8],
) {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let rest = path
        .strip_prefix("/owner/private.git")
        .or_else(|| path.strip_prefix("/owner/private"))
        .unwrap_or(path);
    let mut cgi = Command::new("git");
    cgi.arg("http-backend")
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_HTTP_EXPORT_ALL", "1")
        .env("REQUEST_METHOD", method)
        .env("PATH_TRANSLATED", format!("{}{rest}", bare.display()))
        .env("QUERY_STRING", query)
        .env("REMOTE_ADDR", "127.0.0.1")
        .env("CONTENT_LENGTH", body.len().to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    for (name, variable) in [
        ("content-type", "CONTENT_TYPE"),
        ("content-encoding", "HTTP_CONTENT_ENCODING"),
        ("git-protocol", "HTTP_GIT_PROTOCOL"),
    ] {
        if let Some(value) = header(name) {
            cgi.env(variable, value);
        }
    }
    let mut child = cgi.spawn().unwrap();
    child.stdin.take().unwrap().write_all(body).unwrap();
    let out = child.wait_with_output().unwrap().stdout;
    let split = out
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map_or((out.len(), 0), |at| (at, 4));
    let cgi_head = String::from_utf8_lossy(&out[..split.0]).into_owned();
    let mut status = "200 OK".to_string();
    let mut response = String::new();
    for line in cgi_head.lines() {
        if let Some(value) = line.strip_prefix("Status:") {
            status = value.trim().to_string();
        } else if !line.is_empty() {
            response.push_str(line);
            response.push_str("\r\n");
        }
    }
    let _ = stream
        .write_all(format!("HTTP/1.1 {status}\r\n{response}Connection: close\r\n\r\n").as_bytes());
    let _ = stream.write_all(&out[split.0 + split.1..]);
}

/// Every request in `requests` that carried an `Authorization` header.
fn authorized_requests(requests: &Requests) -> usize {
    header_names_each(requests)
        .iter()
        .filter(|names| names.iter().any(|name| name == "authorization"))
        .count()
}

fn header_names_each(requests: &Requests) -> Vec<Vec<String>> {
    requests
        .lock()
        .unwrap()
        .iter()
        .map(|head| {
            head.lines()
                .skip(1)
                .filter_map(|line| line.split_once(':'))
                .map(|(name, _)| name.trim().to_ascii_lowercase())
                .collect()
        })
        .collect()
}

/// Every file under `dir` whose bytes contain `needle`.
fn files_holding(dir: &Path, needle: &[u8]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(next) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&next) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if std::fs::read(&path)
                .is_ok_and(|bytes| bytes.windows(needle.len()).any(|w| w == needle))
            {
                found.push(path);
            }
        }
    }
    found
}

impl Fx {
    /// The fixture as a hardened hosted checkout of a private repository
    /// sees it: every branch fetched (fetch-depth: 0), no stored
    /// credential, and `origin` pointed at an endpoint that answers as
    /// `mode` says. Returns the URL and what the endpoint receives.
    fn make_token_private(&self, mode: Origin) -> (String, Requests) {
        self.git(&["fetch", "-q", "origin"]);
        let requests = Requests::default();
        let base = http_origin(&self.origin, mode, requests.clone());
        let url = format!("{base}/owner/private.git");
        self.git(&["remote", "set-url", "origin", &url]);
        (url, requests)
    }

    /// `codeflow ci` as the managed policy step runs it: the runner's
    /// server URL and repository, the run's token in `token` (none when
    /// `None`), HOME and the global git config in the fixture folder.
    fn ci_with_token(&self, server: &str, token: Option<&str>, args: &[&str]) -> (i32, String) {
        let event = event_file(self, "main");
        let mut command = Command::new(env!("CARGO_BIN_EXE_codeflow"));
        clean_env(&mut command)
            .arg("ci")
            .args(args)
            .env("HOME", self.root.parent().unwrap())
            .env("GITHUB_ACTIONS", "true")
            .env("GITHUB_EVENT_NAME", "pull_request_target")
            .env("GITHUB_EVENT_PATH", event)
            .env("GITHUB_SERVER_URL", server)
            .env("GITHUB_REPOSITORY", "owner/private")
            .env("CODEFLOW_PR_BODY", HOSTED_BODY)
            .env_remove("CODEFLOW_CI_TOKEN")
            .current_dir(&self.root);
        if let Some(token) = token {
            command.env("CODEFLOW_CI_TOKEN", token);
        }
        output(&command.output().unwrap())
    }

    /// The task branch's range on line A, as the policy step passes it.
    fn line_range(&self, head: &str) -> Vec<String> {
        let base = self.git(&["rev-parse", LINE_A]);
        [
            "--base",
            &base,
            "--head",
            head,
            "--branch",
            "task/TSK-001-work",
            "--into",
            LINE_A,
        ]
        .iter()
        .map(|s| (*s).to_string())
        .collect()
    }
}

/// The server URL part of a fixture origin URL.
fn server_of(url: &str) -> String {
    url.strip_suffix("/owner/private.git").unwrap().to_string()
}

/// Asserts the token appears in no output, no git config and no file.
fn token_left_no_trace(fx: &Fx, result: &(i32, String)) {
    let encoded = basic_for(FAKE_TOKEN);
    let encoded = encoded.strip_prefix("basic ").unwrap();
    for needle in [FAKE_TOKEN, encoded] {
        assert!(!result.1.contains(needle), "the token reached the output");
        let config = fx.git(&["config", "--list", "--show-origin"]);
        assert!(!config.contains(needle), "the token reached git config");
        let holding = files_holding(fx.root.parent().unwrap(), needle.as_bytes());
        assert!(holding.is_empty(), "the token reached files: {holding:?}");
    }
}

/// TSK-1252 AC-1, AC-3, AC-6: a hardened checkout of a private repository
/// (no stored credential) learns the default branch from the destination
/// with the run's token, sent only there, and passes; the token is left in
/// no output, git config or file.
#[test]
fn the_run_token_answers_a_private_destination() {
    let fx = Fx::new(false);
    let head = fx.task_on_line();
    let (url, requests) = fx.make_token_private(Origin::Requires(FAKE_TOKEN.into()));
    let range = fx.line_range(&head);
    let args: Vec<&str> = range.iter().map(String::as_str).collect();
    let result = fx.ci_with_token(&server_of(&url), Some(FAKE_TOKEN), &args);
    println!("{}", result.1);
    passes(&result, "the run's token on a private destination");
    let seen = requests.lock().unwrap().len();
    assert!(seen > 0, "the destination was never asked");
    assert_eq!(
        authorized_requests(&requests),
        seen,
        "every request to the destination carries the token"
    );
    token_left_no_trace(&fx, &result);
}

/// TSK-1252 AC-2, AC-6: with no token the private destination refuses and
/// `codeflow ci` fails closed, naming the missing input.
#[test]
fn a_missing_run_token_refuses_and_names_the_input() {
    let fx = Fx::new(false);
    let head = fx.task_on_line();
    let (url, requests) = fx.make_token_private(Origin::Requires(FAKE_TOKEN.into()));
    let range = fx.line_range(&head);
    let args: Vec<&str> = range.iter().map(String::as_str).collect();
    let result = fx.ci_with_token(&server_of(&url), None, &args);
    println!("{}", result.1);
    refuses_for_the_credential(&result, &requests);
    assert!(
        result.1.contains("The missing input is CODEFLOW_CI_TOKEN"),
        "{}",
        result.1
    );
}

/// TSK-1252 AC-2: a token the destination rejects, and a token without
/// read access, both fail closed with the credential message.
#[test]
fn a_rejected_or_unpermitted_run_token_refuses() {
    for (mode, what) in [
        (Origin::Requires("ghs_otherToken".into()), "rejected"),
        (Origin::NoAccess(FAKE_TOKEN.into()), "without read access"),
    ] {
        let fx = Fx::new(false);
        let head = fx.task_on_line();
        let (url, requests) = fx.make_token_private(mode);
        let range = fx.line_range(&head);
        let args: Vec<&str> = range.iter().map(String::as_str).collect();
        let result = fx.ci_with_token(&server_of(&url), Some(FAKE_TOKEN), &args);
        println!("{what}:\n{}", result.1);
        assert_ne!(result.0, 0, "{what}: {}", result.1);
        assert!(!requests.lock().unwrap().is_empty(), "{what}: never asked");
        for needle in [
            NEEDS_CREDENTIAL,
            "The destination did not accept the run's token (CODEFLOW_CI_TOKEN)",
        ] {
            assert!(
                result.1.contains(needle),
                "{what}: missing {needle:?}:\n{}",
                result.1
            );
        }
        token_left_no_trace(&fx, &result);
    }
}

/// TSK-1252 AC-3: a destination that redirects to another host never
/// passes the token on; git does not follow the redirect and the run
/// fails closed.
#[test]
fn a_redirect_never_carries_the_run_token_to_another_host() {
    let fx = Fx::new(false);
    let head = fx.task_on_line();
    let elsewhere = Requests::default();
    let other = http_origin(
        &fx.origin,
        Origin::Requires(FAKE_TOKEN.into()),
        elsewhere.clone(),
    );
    let other = other.replace("127.0.0.1", "localhost");
    let (url, requests) = fx.make_token_private(Origin::RedirectTo(other));
    let range = fx.line_range(&head);
    let args: Vec<&str> = range.iter().map(String::as_str).collect();
    let result = fx.ci_with_token(&server_of(&url), Some(FAKE_TOKEN), &args);
    println!("{}", result.1);
    assert_ne!(result.0, 0, "{}", result.1);
    assert!(!requests.lock().unwrap().is_empty(), "never asked");
    assert_eq!(
        authorized_requests(&elsewhere),
        0,
        "the token reached the redirect target: {:?}",
        elsewhere.lock().unwrap()
    );
    token_left_no_trace(&fx, &result);
}

/// TSK-1252 AC-3: a destination that is not the run's own repository (a
/// rewritten `origin`) never receives the token; the run says why and
/// fails closed.
#[test]
fn a_destination_other_than_the_run_repository_gets_no_token() {
    let fx = Fx::new(false);
    let head = fx.task_on_line();
    let (_, requests) = fx.make_token_private(Origin::Requires(FAKE_TOKEN.into()));
    let range = fx.line_range(&head);
    let args: Vec<&str> = range.iter().map(String::as_str).collect();
    let result = fx.ci_with_token("https://github.com", Some(FAKE_TOKEN), &args);
    println!("{}", result.1);
    refuses_for_the_credential(&result, &requests);
    assert!(
        result
            .1
            .contains("CODEFLOW_CI_TOKEN was given but not sent"),
        "{}",
        result.1
    );
    token_left_no_trace(&fx, &result);
}

// ---------------------------------------------------------------------------
// TSK-1252 AC-6, AC-12: the scaffolded policy workflow, run step by step on a
// private-style remote (a local HTTP origin that requires the run's token)
// ---------------------------------------------------------------------------

/// The policy workflow `codeflow init` writes and `codeflow update`
/// manages; the managed baseline equals this asset byte for byte
/// (`manifest_consistency`).
#[cfg(unix)]
const POLICY_WORKFLOW: &str = include_str!("../../../assets/base/ci/codeflow-policy.yml");

/// The pull request the job judges: number 1, the task branch into line A,
/// with `main` as the authority.
#[cfg(unix)]
struct Pull {
    authority: String,
    base: String,
    head: String,
}

/// One run of the managed policy job.
#[cfg(unix)]
struct JobRun {
    /// Every step's output, with the values the job masked shown as `***`.
    log: String,
    /// The step that failed; `None` when every step passed.
    failed: Option<String>,
    /// The header blocks the origin received while each step ran.
    requests_by_step: Vec<(String, Vec<String>)>,
    /// The header blocks the API received while each step ran.
    api_by_step: Vec<(String, Vec<String>)>,
    /// The runner's folder: the checkout, HOME and the runner's temp.
    runner: PathBuf,
    checkout: PathBuf,
}

/// The task branch on line A published as pull request 1 on a private-style
/// origin that serves only a request carrying `FAKE_TOKEN`. Returns the
/// pull request, the origin's server URL and what the origin receives.
#[cfg(unix)]
fn private_pull(fx: &Fx) -> (Pull, String, Requests) {
    // The shared id registry a maintainer seeds once, on the origin.
    let seed = clean_env(&mut Command::new(env!("CARGO_BIN_EXE_codeflow")))
        .args(["ids", "seed"])
        .current_dir(&fx.root)
        .output()
        .unwrap();
    assert!(seed.status.success(), "{}", output(&seed).1);
    if fx
        .git(&["ls-remote", "origin", "codeflow/registry"])
        .is_empty()
    {
        fx.git(&["push", "-q", "origin", "codeflow/registry"]);
    }
    let head = fx.task_on_line();
    fx.git(&[
        "push",
        "-q",
        fx.origin.to_str().unwrap(),
        "HEAD:refs/pull/1/head",
    ]);
    let requests = Requests::default();
    let server = http_origin(
        &fx.origin,
        Origin::Requires(FAKE_TOKEN.into()),
        requests.clone(),
    );
    let pull = Pull {
        authority: fx.git(&["rev-parse", "main"]),
        base: fx.git(&["rev-parse", LINE_A]),
        head,
    };
    (pull, server, requests)
}

/// The repository's API, as the policy job reads it: a request carrying
/// the run's token (`Authorization: Bearer`) is answered by path, and any
/// other is refused with `401`. The pull request read gets `json`, as
/// `GET /repos/<repository>/pulls/<number>` does; the host rules and
/// rulesets reads get empty lists; the head's check runs and commit
/// statuses are empty, so no other producer of a trusted name is on it.
/// Every request's header block is kept in `requests`. Returns its base URL.
#[cfg(unix)]
fn api_origin(json: String, requests: Requests) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let Some((head, _)) = read_request(&mut stream) else {
                continue;
            };
            requests.lock().unwrap().push(head.clone());
            let path = head.split_whitespace().nth(1).unwrap_or_default();
            let path = path.split('?').next().unwrap_or_default();
            // As the API of a private repository: a read without the run's
            // token is refused, so a step that stops sending it fails.
            let bearer = format!("bearer {FAKE_TOKEN}");
            let authorized = head.lines().skip(1).any(|line| {
                line.split_once(':').is_some_and(|(key, value)| {
                    key.trim().eq_ignore_ascii_case("authorization")
                        && value.trim().eq_ignore_ascii_case(&bearer)
                })
            });
            if !authorized {
                let _ = stream.write_all(
                    b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
                continue;
            }
            let body = if path.ends_with("/check-runs") {
                "{\"total_count\": 0, \"check_runs\": []}"
            } else if path.ends_with("/statuses")
                || path.contains("/rules/branches/")
                || path.ends_with("/rulesets")
            {
                "[]"
            } else {
                json.as_str()
            };
            let _ = stream.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            );
        }
    });
    format!("http://127.0.0.1:{port}")
}

/// The value of one `${{ expression }}` the job uses, as GitHub fills it
/// in for this pull request. An expression the model does not know fails
/// the test, so a template change cannot pass unseen.
#[cfg(unix)]
fn expression(
    expr: &str,
    pull: &Pull,
    temp: &Path,
    token: &str,
    outputs: &std::collections::HashMap<String, String>,
) -> String {
    match expr {
        "github.event_name" => "pull_request_target".into(),
        "github.event.repository.default_branch" => "main".into(),
        "github.sha" => pull.authority.clone(),
        "github.token" => token.into(),
        "github.event.pull_request.number" => "1".into(),
        "github.event.pull_request.base.sha" => pull.base.clone(),
        "github.event.pull_request.base.ref" => LINE_A.into(),
        "github.event.pull_request.head.sha" => pull.head.clone(),
        "github.event.pull_request.head.ref" => "task/TSK-001-work".into(),
        "runner.temp" => temp.display().to_string(),
        // The head is in this repository, so the actor is passed.
        "github.event.pull_request.head.repo.full_name == github.repository && github.actor || 'unknown'" => {
            "fixture-actor".into()
        }
        other if other.starts_with("steps.") => outputs.get(other).cloned().unwrap_or_default(),
        other => panic!("the job uses the expression `{other}`, which this runner does not model"),
    }
}

/// `text` with every `${{ ... }}` replaced by `value(expression)`.
#[cfg(unix)]
fn substitute(text: &str, value: impl Fn(&str) -> String) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("${{") {
        out.push_str(&rest[..start]);
        let end = start + rest[start..].find("}}").unwrap();
        out.push_str(&value(rest[start + 3..end].trim()));
        rest = &rest[end + 2..];
    }
    out.push_str(rest);
    out
}

/// The variables the runner sets for every step of this job.
#[cfg(unix)]
fn runner_env(runner: &Path, server: &str, api: &str, pull: &Pull) -> Vec<(String, String)> {
    let bin = Path::new(env!("CARGO_BIN_EXE_codeflow")).parent().unwrap();
    let event = runner.join("event.json");
    std::fs::write(
        &event,
        format!(
            "{{\"repository\": {{\"default_branch\": \"main\", \"full_name\": \"owner/private\"}}, \"pull_request\": {{\"number\": 1, \"base\": {{\"ref\": \"{LINE_A}\", \"sha\": \"{}\", \"repo\": {{\"full_name\": \"owner/private\"}}}}, \"head\": {{\"ref\": \"task/TSK-001-work\", \"sha\": \"{}\", \"repo\": {{\"full_name\": \"owner/private\"}}}}}}}}",
            pull.base, pull.head
        ),
    )
    .unwrap();
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let runner_path = |name: &str| runner.join(name).display().to_string();
    [
        ("PATH", path),
        ("HOME", runner_path("home")),
        ("RUNNER_TEMP", runner_path("temp")),
        ("GITHUB_STEP_SUMMARY", runner_path("summary.md")),
        ("GITHUB_PATH", runner_path("path.txt")),
        ("GITHUB_EVENT_PATH", event.display().to_string()),
        ("CODEFLOW_HOME", isolated_home().display().to_string()),
        ("GITHUB_ACTIONS", "true".into()),
        ("GITHUB_EVENT_NAME", "pull_request_target".into()),
        ("GITHUB_SERVER_URL", server.into()),
        ("GITHUB_API_URL", api.into()),
        ("GITHUB_REPOSITORY", "owner/private".into()),
        (
            "GITHUB_WORKFLOW_REF",
            "owner/private/.github/workflows/codeflow-policy.yml@refs/heads/main".into(),
        ),
        ("GITHUB_ACTOR", "fixture-actor".into()),
        ("GITHUB_REF", "refs/heads/main".into()),
        ("GITHUB_SHA", pull.authority.clone()),
        ("GITHUB_BASE_REF", LINE_A.into()),
        ("GITHUB_HEAD_REF", "task/TSK-001-work".into()),
        ("GIT_CONFIG_NOSYSTEM", "1".into()),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_string(), value))
    .collect()
}

/// A command with only `env` set, as a runner step starts.
#[cfg(unix)]
fn step_command(program: &str, env: &[(String, String)], dir: &Path) -> Command {
    let mut command = Command::new(program);
    command
        .env_clear()
        .envs(env.iter().map(|(k, v)| (k, v)))
        .current_dir(dir);
    command
}

/// `actions/checkout` as the step's `with:` asks: every branch and tag
/// fetched over HTTP with the run's token for that one fetch, then
/// `with.ref` detached. A checkout that persists credentials leaves the
/// header in the checkout's git config, as the action does.
#[cfg(unix)]
fn checkout(
    step: &serde_yaml::Value,
    dir: &Path,
    env: &[(String, String)],
    reference: &str,
) -> (bool, String) {
    let server = &env
        .iter()
        .find(|(k, _)| k == "GITHUB_SERVER_URL")
        .unwrap()
        .1;
    let header = format!("http.{server}/.extraheader");
    let value = format!("AUTHORIZATION: {}", basic_for(FAKE_TOKEN));
    let parent = dir.parent().unwrap();
    let mut log = String::new();
    let mut git = |args: &[&str], with_header: bool| {
        let mut command = step_command("git", env, if dir.exists() { dir } else { parent });
        if with_header {
            command
                .env("GIT_CONFIG_COUNT", "1")
                .env("GIT_CONFIG_KEY_0", &header)
                .env("GIT_CONFIG_VALUE_0", &value);
        }
        let out = command.args(args).output().unwrap();
        log.push_str(&output(&out).1);
        out.status.success()
    };
    let url = format!("{server}/owner/private");
    let ok = git(&["init", "-q", dir.to_str().unwrap()], false)
        && git(&["remote", "add", "origin", &url], false)
        && git(
            &[
                "fetch",
                "-q",
                "--no-tags",
                "origin",
                "+refs/heads/*:refs/remotes/origin/*",
                "+refs/tags/*:refs/tags/*",
            ],
            true,
        )
        && git(&["checkout", "-q", "--detach", reference], false);
    if ok && step["with"]["persist-credentials"].as_bool() != Some(false) {
        git(&["config", "--local", &header, &value], false);
    }
    (ok, log)
}

/// Run one `run:` step as the runner's default bash shell runs it
/// (`bash --noprofile --norc -eo pipefail`). Returns whether it passed,
/// its output and the `key=value` lines it wrote to `GITHUB_OUTPUT`.
#[cfg(unix)]
fn run_step(
    script: &str,
    env: &[(String, String)],
    dir: &Path,
    runner: &Path,
) -> (bool, String, Vec<(String, String)>) {
    let file = runner.join("step.sh");
    let outputs = runner.join("output.txt");
    std::fs::write(&file, script).unwrap();
    std::fs::write(&outputs, "").unwrap();
    let out = step_command("bash", env, dir)
        .env("GITHUB_OUTPUT", &outputs)
        .args(["--noprofile", "--norc", "-eo", "pipefail"])
        .arg(&file)
        .output()
        .unwrap();
    let written = std::fs::read_to_string(&outputs)
        .unwrap()
        .lines()
        .filter_map(|line| line.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    (out.status.success(), output(&out).1, written)
}

/// The step's output as the runner logs it: `::add-mask::` lines add a
/// mask and are not shown, and every masked value reads `***`.
#[cfg(unix)]
fn masked(text: &str, masks: &mut Vec<String>) -> String {
    for line in text.lines() {
        if let Some(value) = line.trim().strip_prefix("::add-mask::") {
            masks.push(value.to_string());
        }
    }
    let mut shown = String::new();
    for line in text
        .lines()
        .filter(|line| !line.trim().starts_with("::add-mask::"))
    {
        shown.push_str(line);
        shown.push('\n');
    }
    for mask in masks.iter().filter(|mask| !mask.is_empty()) {
        shown = shown.replace(mask.as_str(), "***");
    }
    shown
}

/// Run the managed policy job (`jobs.commit-lint` of the scaffolded
/// `codeflow-policy.yml`) for `pull` against the origin at `server`, step
/// by step, stopping at the first failed step as the runner does. Every
/// step gets the run's token where the workflow passes `github.token`,
/// except that `codeflow ci` gets `ci_token` (empty when `None`, as a run
/// without the token gives it). The install step is not run: it downloads
/// a release, so the test's own binary is on PATH instead.
#[cfg(unix)]
fn run_policy_job(
    fx: &Fx,
    server: &str,
    requests: &Requests,
    pull: &Pull,
    ci_token: Option<&str>,
) -> JobRun {
    let workflow: serde_yaml::Value = serde_yaml::from_str(POLICY_WORKFLOW).unwrap();
    let steps = workflow["jobs"]["commit-lint"]["steps"]
        .as_sequence()
        .unwrap();
    let runner = fx.root.parent().unwrap().join("runner");
    let checkout_dir = runner.join("work");
    let temp = runner.join("temp");
    // The runner's workspace exists, empty, before the first step.
    for dir in [runner.join("home"), temp.clone(), checkout_dir.clone()] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let pull_json = format!(
        "{{\"head\": {{\"sha\": \"{}\"}}, \"base\": {{\"ref\": \"{LINE_A}\"}}, \"body\": {}}}",
        pull.head,
        serde_json::to_string(&format!("{HOSTED_BODY}- Not tested: none\n")).unwrap()
    );
    let api_requests = Requests::default();
    let base_env = runner_env(
        &runner,
        server,
        &api_origin(pull_json, api_requests.clone()),
        pull,
    );
    let mut outputs = std::collections::HashMap::new();
    let mut masks = Vec::new();
    let mut run = JobRun {
        log: String::new(),
        failed: None,
        requests_by_step: Vec::new(),
        api_by_step: Vec::new(),
        runner: runner.clone(),
        checkout: checkout_dir.clone(),
    };
    for step in steps {
        let name = step["name"]
            .as_str()
            .or(step["uses"].as_str())
            .unwrap()
            .to_string();
        if let Some(condition) = step["if"].as_str() {
            assert_eq!(
                condition, "github.event_name == 'pull_request_target'",
                "{name}"
            );
        }
        let mut env = base_env.clone();
        for (key, value) in step["env"].as_mapping().into_iter().flatten() {
            let key = key.as_str().unwrap();
            let token = if key == "CODEFLOW_CI_TOKEN" {
                ci_token.unwrap_or("")
            } else {
                FAKE_TOKEN
            };
            let value = substitute(value.as_str().unwrap(), |e| {
                expression(e, pull, &temp, token, &outputs)
            });
            env.push((key.to_string(), value));
        }
        let before = requests.lock().unwrap().len();
        let api_before = api_requests.lock().unwrap().len();
        let (ok, text) = if let Some(uses) = step["uses"].as_str() {
            assert!(
                uses.starts_with("actions/checkout@"),
                "unmodelled action {uses}"
            );
            let reference = substitute(step["with"]["ref"].as_str().unwrap(), |e| {
                expression(e, pull, &temp, FAKE_TOKEN, &outputs)
            });
            checkout(step, &checkout_dir, &env, &reference)
        } else if name.starts_with("Install codeflow") {
            (
                true,
                "not run: the test's codeflow is on PATH\n".to_string(),
            )
        } else {
            let (ok, text, written) =
                run_step(step["run"].as_str().unwrap(), &env, &checkout_dir, &runner);
            if let Some(id) = step["id"].as_str() {
                for (key, value) in written {
                    outputs.insert(format!("steps.{id}.outputs.{key}"), value);
                }
            }
            (ok, text)
        };
        let seen = requests.lock().unwrap()[before..].to_vec();
        run.requests_by_step.push((name.clone(), seen));
        let api_seen = api_requests.lock().unwrap()[api_before..].to_vec();
        run.api_by_step.push((name.clone(), api_seen));
        run.log.push_str("== ");
        run.log.push_str(&name);
        run.log.push('\n');
        run.log.push_str(&masked(&text, &mut masks));
        if !ok {
            run.failed = Some(name);
            break;
        }
    }
    run
}

/// The run's token, raw and as the `Authorization` value carries it.
#[cfg(unix)]
fn token_forms() -> [String; 2] {
    let encoded = basic_for(FAKE_TOKEN);
    [
        FAKE_TOKEN.to_string(),
        encoded.trim_start_matches("basic ").to_string(),
    ]
}

#[cfg(unix)]
fn carries_token(head: &str) -> bool {
    head.lines()
        .skip(1)
        .any(|line| line.to_ascii_lowercase().starts_with("authorization:"))
}

/// TSK-1252 AC-6, AC-11, AC-12 (journey): the scaffolded policy job, run
/// step by step against a private-style origin, passes a valid pull request
/// into an integration line with only the run's token: the checkout keeps
/// no credential, the fetch steps and `codeflow ci` each send the token
/// for themselves, the host-rules and producer-refusal steps (TSK-1177)
/// read the API with it, and the token is in no log line, git config or
/// file.
/// Repository code that runs after the job's steps finds no checkout
/// credential: the origin refuses it.
#[test]
#[cfg(unix)]
fn the_scaffolded_policy_job_passes_a_private_remote_with_only_the_run_token() {
    let fx = Fx::new(false);
    let (pull, server, requests) = private_pull(&fx);
    let run = run_policy_job(&fx, &server, &requests, &pull, Some(FAKE_TOKEN));
    println!("{}", run.log);
    assert_eq!(run.failed, None, "{}", run.log);
    assert!(run.log.contains("codeflow ci: ok Passed"), "{}", run.log);
    for (step, heads) in &run.requests_by_step {
        assert!(
            heads.iter().all(|head| carries_token(head)),
            "{step} asked the origin without the token"
        );
    }
    for name in [
        "actions/checkout",
        "Fetch the pull request's base and head as data",
        "codeflow ci (commit + branch + PR-body standards)",
    ] {
        let asked = run
            .requests_by_step
            .iter()
            .any(|(step, heads)| step.starts_with(name) && !heads.is_empty());
        assert!(asked, "{name} never asked the origin");
    }
    // Every API read carries the run's token, and each step that the
    // workflow gives `github.token` for the API asks it.
    for (step, heads) in &run.api_by_step {
        assert!(
            heads.iter().all(|head| carries_token(head)),
            "{step} asked the API without the token"
        );
    }
    for name in [
        "Read the pull request's current body",
        "Read the host rules for the authority line",
        "Refuse another producer of a trusted name",
    ] {
        let asked = run
            .api_by_step
            .iter()
            .any(|(step, heads)| step == name && !heads.is_empty());
        assert!(asked, "{name} never asked the API");
    }
    for needle in [
        "host rules read for main",
        "no other producer of a trusted or authority name is on",
    ] {
        assert!(run.log.contains(needle), "missing {needle:?}:\n{}", run.log);
    }
    for form in token_forms() {
        assert!(!run.log.contains(&form), "the token reached the job log");
        let holding = files_holding(&run.runner, form.as_bytes());
        assert!(holding.is_empty(), "the token reached files: {holding:?}");
    }
    // Repository code after the job: the checkout holds no credential, so
    // the private origin refuses it and it never sends one.
    let env = runner_env(&run.runner, &server, "http://127.0.0.1:9", &pull);
    let config = step_command("git", &env, &run.checkout)
        .args(["config", "--list", "--show-origin"])
        .output()
        .unwrap();
    let config = output(&config).1;
    assert!(
        !config.to_ascii_lowercase().contains("extraheader"),
        "{config}"
    );
    let before = requests.lock().unwrap().len();
    let probe = step_command("git", &env, &run.checkout)
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(["ls-remote", "origin"])
        .output()
        .unwrap();
    assert!(
        !probe.status.success(),
        "repository code read the private origin"
    );
    let after = requests.lock().unwrap()[before..].to_vec();
    assert!(!after.is_empty(), "the probe never asked the origin");
    assert!(
        !after.iter().any(|head| carries_token(head)),
        "repository code sent a credential"
    );
}

/// TSK-1252 AC-6, AC-2 (journey): the same job whose `codeflow ci` step
/// receives no token fails at that step with the credential message naming
/// the missing input, and that step sends the origin no credential.
#[test]
#[cfg(unix)]
fn the_scaffolded_policy_job_refuses_when_codeflow_ci_gets_no_token() {
    let fx = Fx::new(false);
    let (pull, server, requests) = private_pull(&fx);
    let run = run_policy_job(&fx, &server, &requests, &pull, None);
    println!("{}", run.log);
    let ci_step = "codeflow ci (commit + branch + PR-body standards)";
    assert_eq!(run.failed.as_deref(), Some(ci_step), "{}", run.log);
    for needle in [NEEDS_CREDENTIAL, "The missing input is CODEFLOW_CI_TOKEN"] {
        assert!(run.log.contains(needle), "missing {needle:?}:\n{}", run.log);
    }
    let (_, heads) = run
        .requests_by_step
        .iter()
        .find(|(step, _)| step == ci_step)
        .unwrap();
    assert!(!heads.is_empty(), "codeflow ci never asked the origin");
    assert!(
        !heads.iter().any(|head| carries_token(head)),
        "codeflow ci sent a credential it was not given"
    );
}
