//! TSK-1479: an agent's fetch from `origin` and fast-forward push of its own
//! work branch, judged by exec-guard in a repository whose GitHub CLI
//! credential helper is configured for an HTTPS `origin`.
//!
//! Every row is a command string the guard judges; nothing here runs a
//! fetch, a push or a credential helper. The fixtures are built with
//! `git2`, and each test runs in a child of this test binary with the
//! host's Git configuration cut off, so a helper the host configures never
//! changes a verdict.

use super::evaluate_at;
use crate::hooks::policy::{PolicyLevel, SecuritySection};
use crate::hooks::Violation;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// The work branch the fixture checks out.
const WORK: &str = "task/agent-work";
/// The fixture's `origin`, on the loopback host: a guard asks it what it
/// holds only when its tracking refs are missing (a table row deletes
/// them), and a loopback question never leaves this machine
/// (`test_remotes_contract`).
const ORIGIN: &str = "https://localhost/example/project.git";
/// The policy on `origin/main`, the landed authority, which names
/// [`ORIGIN`] in `git.agent_remote_urls`.
const LANDED_POLICY: &str = r#"{"git":{"protected_branches":["main","master","task/held-*"],"branch_prefixes":["feat/","fix/","task/","integration/","codeflow/","rel/"],"release_branch_pattern":"rel/v*","agent_remote_urls":["https://localhost/example/project.git"]}}"#;

/// [`LANDED_POLICY`] with `git.agent_remote_urls` set to `urls`, written as
/// JSON, or left out when `None`.
fn landed_urls(urls: Option<&str>) -> String {
    let key = urls.map_or_else(String::new, |urls| {
        format!(r#","agent_remote_urls":{urls}"#)
    });
    format!(
        r#"{{"git":{{"protected_branches":["main","master","task/held-*"],"branch_prefixes":["feat/","fix/","task/","integration/","codeflow/","rel/"],"release_branch_pattern":"rel/v*"{key}}}}}"#
    )
}

/// Moves `main` and `origin/main` to a new commit holding `policy`, so it
/// becomes the landed policy.
fn reland(repo: &git2::Repository, policy: &str) {
    let head = repo
        .find_reference("refs/remotes/origin/main")
        .unwrap()
        .target()
        .unwrap();
    let landed = commit(repo, policy, Some(head));
    repo.reference("refs/heads/main", landed, true, "fixture")
        .unwrap();
    repo.reference("refs/remotes/origin/main", landed, true, "fixture")
        .unwrap();
}
/// The work branch's own policy, which adds the prefix `wip/`.
const WORK_POLICY: &str = r#"{"git":{"protected_branches":["main","master","task/held-*"],"branch_prefixes":["feat/","fix/","task/","integration/","codeflow/","rel/","wip/"],"release_branch_pattern":"rel/v*"}}"#;
/// The GitHub CLI helper as `gh auth setup-git` writes it for one host,
/// here [`ORIGIN`]'s.
const GH_HELPER: &str =
    "[credential \"https://localhost\"]\n\thelper =\n\thelper = !/usr/local/bin/gh auth git-credential\n";
/// The same helper for every host, found on `PATH`.
const PLAIN_HELPER: &str = "[credential]\n\thelper = !gh auth git-credential\n";

/// Runs `test` again in a child of this test binary with the host's Git
/// configuration, home and environment cut off; returns `true` in that
/// child, which then runs the rows.
fn isolated(test: &str) -> bool {
    isolated_with(test, None)
}

/// [`isolated`], with `system` as the child's system Git configuration
/// file when given.
fn isolated_with(test: &str, system: Option<&str>) -> bool {
    isolated_with_global(test, system, None)
}

/// [`isolated_with`], with `global` as the child's global Git
/// configuration file when given.
fn isolated_with_global(test: &str, system: Option<&str>, global: Option<&str>) -> bool {
    const CHILD: &str = "CODEFLOW_TSK1479_TRANSPORT_CHILD";
    if std::env::var(CHILD).as_deref() == Ok(test) {
        return true;
    }
    let home = tempfile::tempdir().unwrap();
    let global_file = home.path().join("global-gitconfig");
    let system_file = home.path().join("system-gitconfig");
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "--exact",
            &format!("hooks::exec_guard::agent_transport_tests::{test}"),
            "--nocapture",
            "--test-threads",
            "1",
        ])
        .env_clear()
        .env(CHILD, test)
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", home.path())
        .env("TMPDIR", std::env::temp_dir());
    if let Some(contents) = global {
        std::fs::write(&global_file, contents).unwrap();
        command.env("GIT_CONFIG_GLOBAL", &global_file);
    } else {
        command.env("GIT_CONFIG_GLOBAL", "/dev/null");
    }
    if let Some(contents) = system {
        std::fs::write(&system_file, contents).unwrap();
        command.env("GIT_CONFIG_SYSTEM", &system_file);
    } else {
        command
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1");
    }
    let output = command.output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    false
}

/// A repository on [`WORK`] with `main` and `origin/main` holding
/// [`LANDED_POLICY`], `origin/HEAD` naming `origin/main`, and `config`
/// appended to its configuration.
struct Fixture {
    _dir: tempfile::TempDir,
    /// The directory holding the repository, for `-C` rows.
    parent: PathBuf,
    root: PathBuf,
    work: git2::Oid,
}

impl Fixture {
    fn new(config: &str) -> Self {
        Self::with(config, |_, _| {})
    }

    fn with(config: &str, setup: impl FnOnce(&git2::Repository, &Path)) -> Self {
        Self::landed(LANDED_POLICY, config, setup)
    }

    /// [`Fixture::with`], with `landed` as the policy on `main` and
    /// `origin/main`.
    fn landed(landed: &str, config: &str, setup: impl FnOnce(&git2::Repository, &Path)) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let parent = crate::portable_path::canonicalize(dir.path()).unwrap();
        let root = parent.join("repo");
        let mut options = git2::RepositoryInitOptions::new();
        options.initial_head("main").unwrap();
        let repo = git2::Repository::init_opts(&root, &options).unwrap();
        let main = commit(&repo, landed, None);
        let work = commit(&repo, WORK_POLICY, Some(main));
        repo.reference("refs/heads/main", main, true, "fixture")
            .unwrap();
        repo.reference(&format!("refs/heads/{WORK}"), work, true, "fixture")
            .unwrap();
        repo.remote("origin", ORIGIN).unwrap();
        repo.reference("refs/remotes/origin/main", main, true, "fixture")
            .unwrap();
        repo.reference_symbolic(
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
            true,
            "fixture",
        )
        .unwrap();
        repo.set_head(&format!("refs/heads/{WORK}")).unwrap();
        repo.checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
            .unwrap();
        append(&root.join(".git").join("config"), config.as_bytes());
        setup(&repo, &root);
        Self {
            _dir: dir,
            parent,
            root,
            work,
        }
    }
}

fn append(path: &Path, bytes: &[u8]) {
    use std::io::Write as _;
    std::fs::OpenOptions::new()
        .append(true)
        .open(path)
        .unwrap()
        .write_all(bytes)
        .unwrap();
}

fn commit(repo: &git2::Repository, policy: &str, parent: Option<git2::Oid>) -> git2::Oid {
    let blob = repo.blob(policy.as_bytes()).unwrap();
    let mut inner = repo.treebuilder(None).unwrap();
    inner.insert("policy.json", blob, 0o100_644).unwrap();
    let inner = inner.write().unwrap();
    let readme = repo.blob(b"fixture\n").unwrap();
    let mut top = repo.treebuilder(None).unwrap();
    top.insert(".codeflow", inner, 0o040_000).unwrap();
    top.insert("README.md", readme, 0o100_644).unwrap();
    let tree = repo.find_tree(top.write().unwrap()).unwrap();
    let sig = git2::Signature::now("Fixture", "fixture@example.invalid").unwrap();
    let parents: Vec<git2::Commit<'_>> = parent
        .map(|oid| repo.find_commit(oid).unwrap())
        .into_iter()
        .collect();
    let parents: Vec<&git2::Commit<'_>> = parents.iter().collect();
    repo.commit(None, &sig, &sig, "fixture", &tree, &parents)
        .unwrap()
}

fn verdict(cwd: &Path, command: &str) -> Vec<Violation> {
    evaluate_at(
        command,
        &SecuritySection::default(),
        PolicyLevel::Block,
        cwd,
        cwd,
    )
}

/// The finding the GitHub CLI helper body draws from the account rule.
fn account(found: &[Violation]) -> bool {
    found.iter().any(|finding| {
        finding.rule == "security.outward_actions" && finding.message.starts_with("account action:")
    })
}

fn blocked(found: &[Violation]) -> bool {
    found
        .iter()
        .any(|finding| finding.level == PolicyLevel::Block)
}

fn shown(found: &[Violation]) -> String {
    found
        .iter()
        .map(|finding| format!("{}: {}", finding.rule, finding.message))
        .collect::<Vec<_>>()
        .join(" | ")
}

/// Each row passes with no finding.
fn expect_pass(cwd: &Path, rows: &[String], wrong: &mut Vec<String>) {
    for row in rows {
        let found = verdict(cwd, row);
        if !found.is_empty() {
            wrong.push(format!("should pass: {row}: {}", shown(&found)));
        }
    }
}

/// Each row keeps the account finding on the helper body, so the
/// admission did not apply and the line is refused.
fn expect_account(cwd: &Path, rows: &[String], wrong: &mut Vec<String>) {
    for row in rows {
        let found = verdict(cwd, row);
        if !(account(&found) && blocked(&found)) {
            wrong.push(format!(
                "should keep the account finding: {row}: {}",
                shown(&found)
            ));
        }
    }
}

/// Each row is refused, by the account finding or by another rule that
/// stops the guard reading the line's programs.
fn expect_refused(cwd: &Path, rows: &[String], wrong: &mut Vec<String>) {
    for row in rows {
        let found = verdict(cwd, row);
        if !blocked(&found) {
            wrong.push(format!("should refuse: {row}: {}", shown(&found)));
        }
    }
}

fn rows(lines: &[&str]) -> Vec<String> {
    lines.iter().map(|line| (*line).to_string()).collect()
}

fn report(wrong: &[String]) {
    assert!(
        wrong.is_empty(),
        "{} row(s) judged otherwise:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// AC-10: the admitted fetch and push forms, refused before the change
/// and passing after, with the helper for one host and for every host.
#[test]
fn admitted_forms_pass_with_the_github_cli_helper() {
    if !isolated("admitted_forms_pass_with_the_github_cli_helper") {
        return;
    }
    let mut wrong = Vec::new();
    for helper in [GH_HELPER, PLAIN_HELPER] {
        let f = Fixture::new(helper);
        let sha = f.work.to_string();
        let mut lines = rows(&[
            "git fetch",
            "git fetch origin",
            "git fetch -q --prune origin main",
            "git fetch --quiet -p origin main task/agent-work",
            "git push origin HEAD:refs/heads/task/agent-work",
            "git push -u origin HEAD",
            "git push origin task/agent-work",
            "git push --set-upstream -q origin task/agent-work:refs/heads/task/agent-work",
            "git push origin HEAD:refs/heads/fix/agent-other",
            "git push origin HEAD:refs/heads/codeflow/notes",
            "git push origin HEAD:refs/heads/rel/notes",
            "git\tpush  origin   HEAD:refs/heads/feat/agent-x",
        ]);
        lines.push(format!("git push origin {sha}:refs/heads/task/agent-work"));
        expect_pass(&f.root, &lines, &mut wrong);
        expect_pass(
            &f.parent,
            &rows(&[
                "git -C repo fetch origin",
                "git -C repo push origin HEAD:refs/heads/task/agent-work",
            ]),
            &mut wrong,
        );
    }
    // A URL rewrite that does not match `origin` changes nothing.
    let f = Fixture::new(&format!(
        "{GH_HELPER}[url \"https://mirror.example.invalid/\"]\n\tinsteadOf = https://elsewhere.example.invalid/\n"
    ));
    expect_pass(
        &f.root,
        &rows(&[
            "git fetch origin",
            "git push origin HEAD:refs/heads/task/agent-work",
        ]),
        &mut wrong,
    );
    report(&wrong);
}

/// AC-1: fetch forms outside the closed form stay refused.
#[test]
fn refused_fetch_forms_keep_the_account_rule() {
    if !isolated("refused_fetch_forms_keep_the_account_rule") {
        return;
    }
    let f = Fixture::new(GH_HELPER);
    let mut wrong = Vec::new();
    expect_account(
        &f.root,
        &rows(&[
            "git fetch --upload-pack=git-upload-pack origin",
            "git fetch --upload-pack git-upload-pack origin",
            "git fetch https://localhost/example/project.git",
            "git fetch https://localhost/example/other.git main",
            "git fetch /tmp/elsewhere.git",
            "git fetch --all",
            "git fetch --multiple origin",
            "git fetch --recurse-submodules origin",
            "git fetch --recurse-submodules=yes origin",
            "git fetch origin main:main",
            "git fetch origin main:refs/heads/main",
            "git fetch origin +main",
            "git fetch origin +refs/heads/main:refs/remotes/origin/main",
            "git fetch origin tag v1",
            "git fetch --tags origin",
            "git fetch --depth 1 origin",
            "git fetch -v origin",
            "git fetch -- origin",
            "git fetch upstream",
            "git fetch main",
            "git pull",
            "git pull origin main",
            "git pull --rebase origin main",
            "git fetch origin; git fetch origin",
            "git fetch origin && true",
            "git fetch origin | cat",
            "git fetch origin > fetched.txt",
            "git fetch 'origin'",
            "git fetch \"origin\"",
            "git fetch origin # note",
        ]),
        &mut wrong,
    );
    // An ext:: transport stops the program reader, which refuses the line.
    expect_refused(
        &f.root,
        &rows(&[
            "git fetch ext::sh",
            "git fetch origin --upload-pack=ext::sh",
        ]),
        &mut wrong,
    );
    // A configured fetch mapping whose destination is outside
    // `refs/remotes/origin/`.
    for mapping in [
        "+refs/heads/*:refs/heads/*",
        "+refs/heads/*:refs/remotes/other/*",
        "+refs/heads/main:refs/remotes/originx/main",
        "refs/tags/*:refs/tags/*",
    ] {
        let f = Fixture::new(&format!(
            "{GH_HELPER}[remote \"origin\"]\n\tfetch = {mapping}\n"
        ));
        expect_account(
            &f.root,
            &rows(&["git fetch", "git fetch origin"]),
            &mut wrong,
        );
    }
    // A bare fetch whose branch names another remote or a path.
    let f = Fixture::new(&format!(
        "{GH_HELPER}[branch \"task/agent-work\"]\n\tremote = /tmp/elsewhere.git\n"
    ));
    expect_account(&f.root, &rows(&["git fetch"]), &mut wrong);
    report(&wrong);
}

/// AC-2: push forms outside the closed form stay refused.
#[test]
fn refused_push_forms_keep_the_account_rule() {
    if !isolated("refused_push_forms_keep_the_account_rule") {
        return;
    }
    let f = Fixture::with(GH_HELPER, |repo, _| {
        let head = repo.head().unwrap().target().unwrap();
        let object = repo.find_object(head, None).unwrap();
        repo.tag_lightweight("v1", &object, false).unwrap();
    });
    let mut wrong = Vec::new();
    expect_account(
        &f.root,
        &rows(&[
            "git push -f origin HEAD:refs/heads/task/agent-work",
            "git push --force origin HEAD:refs/heads/task/agent-work",
            "git push --force-with-lease origin HEAD:refs/heads/task/agent-work",
            "git push --force-if-includes origin HEAD:refs/heads/task/agent-work",
            "git push origin +HEAD:refs/heads/task/agent-work",
            "git push -d origin task/agent-work",
            "git push --delete origin task/agent-work",
            "git push origin :refs/heads/task/agent-work",
            "git push --mirror origin",
            "git push --all origin",
            "git push --branches origin",
            "git push --tags origin",
            "git push --follow-tags origin HEAD:refs/heads/task/agent-work",
            "git push origin HEAD:refs/tags/v2",
            "git push origin v1",
            "git push origin refs/tags/v1:refs/tags/v1",
            "git push --no-verify origin HEAD:refs/heads/task/agent-work",
            "git push -o ci.skip origin HEAD:refs/heads/task/agent-work",
            "git push --push-option ci.skip origin HEAD:refs/heads/task/agent-work",
            "git push --receive-pack git-receive-pack origin HEAD:refs/heads/task/agent-work",
            "git push --exec git-receive-pack origin HEAD:refs/heads/task/agent-work",
            "git push --repo origin HEAD:refs/heads/task/agent-work",
            "git push --signed origin HEAD:refs/heads/task/agent-work",
            "git push --atomic origin HEAD:refs/heads/task/agent-work",
            "git push --prune origin HEAD:refs/heads/task/agent-work",
            "git push --recurse-submodules=check origin HEAD:refs/heads/task/agent-work",
            "git push -v origin HEAD:refs/heads/task/agent-work",
            "git push",
            "git push origin",
            "git push -u origin",
            "git push upstream HEAD:refs/heads/task/agent-work",
            "git push https://localhost/example/project.git HEAD:refs/heads/task/agent-work",
            "git push /tmp/elsewhere.git HEAD:refs/heads/task/agent-work",
            "git push origin HEAD:refs/heads/task/agent-work HEAD:refs/heads/task/agent-two",
            "git push origin HEAD:task/agent-work",
            "git push origin HEAD:refs/remotes/origin/task/agent-work",
            "git push origin HEAD:refs/heads/task/agent-work:x",
            "git push origin nosuchbranch:refs/heads/task/agent-work",
            "git push origin v1:refs/heads/task/agent-work",
            "git push origin origin/main:refs/heads/task/agent-work",
            "git push origin HEAD~1:refs/heads/task/agent-work",
            "git push origin @:refs/heads/task/agent-work",
            "git push origin task/agent-other",
            "git push origin HEAD:refs/heads/task/agent-work; true",
            "git push origin 'HEAD:refs/heads/task/agent-work'",
        ]),
        &mut wrong,
    );
    // A wildcard refspec stops the program reader, which refuses the line.
    expect_refused(
        &f.root,
        &rows(&["git push origin refs/heads/task/*:refs/heads/task/*"]),
        &mut wrong,
    );
    // The bare forms on a checkout whose current branch is `main`.
    let on_main = Fixture::with(GH_HELPER, |repo, _| {
        repo.set_head("refs/heads/main").unwrap();
    });
    expect_account(
        &on_main.root,
        &rows(&[
            "git push origin HEAD",
            "git push -u origin HEAD",
            "git push origin main",
            "git push origin task/agent-work",
        ]),
        &mut wrong,
    );
    // The bare forms on a detached checkout.
    let detached = Fixture::with(GH_HELPER, |repo, _| {
        let head = repo.head().unwrap().target().unwrap();
        repo.set_head_detached(head).unwrap();
    });
    expect_account(
        &detached.root,
        &rows(&["git push origin HEAD", "git push origin task/agent-work"]),
        &mut wrong,
    );
    // A local tag with the work branch's name.
    let tagged = Fixture::with(GH_HELPER, |repo, _| {
        let head = repo.head().unwrap().target().unwrap();
        let object = repo.find_object(head, None).unwrap();
        repo.tag_lightweight(WORK, &object, false).unwrap();
    });
    expect_account(
        &tagged.root,
        &rows(&[
            "git push origin HEAD",
            "git push origin task/agent-work",
            "git push origin HEAD:refs/heads/task/agent-work",
            "git push origin task/agent-work:refs/heads/task/agent-work",
        ]),
        &mut wrong,
    );
    report(&wrong);
}

/// AC-3: names outside the landed work-branch prefixes, or protected,
/// stay refused; a prefix only the pushed branch's own policy adds does
/// not count.
#[test]
fn refused_names_keep_the_account_rule() {
    if !isolated("refused_names_keep_the_account_rule") {
        return;
    }
    let f = Fixture::new(GH_HELPER);
    let mut wrong = Vec::new();
    let names = [
        "main",
        "master",
        "MAIN",
        "integration/EPC-001-line",
        "integration/release-1",
        "integration",
        "rel/v1",
        "rel/v2.0",
        "codeflow/registry",
        "task/held-one",
        "topic",
        "wip/agent-work",
        "release/1",
        "v1.2.3",
        "task/",
        "task/a..b",
        "task/x.lock",
        "task//x",
        "task/.hidden",
        "HEAD",
    ];
    let lines: Vec<String> = names
        .iter()
        .map(|name| format!("git push origin HEAD:refs/heads/{name}"))
        .collect();
    expect_account(&f.root, &lines, &mut wrong);
    // A checkout whose current branch is a refused name: the bare forms.
    for name in [
        "integration/EPC-001-line",
        "wip/agent-work",
        "task/held-one",
    ] {
        let f = Fixture::with(GH_HELPER, |repo, _| {
            let head = repo.head().unwrap().target().unwrap();
            let commit = repo.find_commit(head).unwrap();
            repo.branch(name, &commit, true).unwrap();
            repo.set_head(&format!("refs/heads/{name}")).unwrap();
        });
        expect_account(
            &f.root,
            &[
                "git push origin HEAD".to_string(),
                format!("git push origin {name}"),
            ],
            &mut wrong,
        );
    }
    report(&wrong);
}

/// AC-4 and AC-5, and AC-1's other configured programs: push and remote
/// settings withhold the admission.
#[test]
fn push_and_remote_settings_withhold_the_admission() {
    if !isolated("push_and_remote_settings_withhold_the_admission") {
        return;
    }
    let mut wrong = Vec::new();
    for setting in [
        "[remote \"origin\"]\n\tpushurl = https://localhost/example/other.git\n",
        "[remote \"origin\"]\n\tpushurl = https://localhost/example/project.git\n",
        "[remote \"origin\"]\n\tpush = refs/heads/*:refs/heads/*\n",
        "[remote \"origin\"]\n\tpush = HEAD:refs/heads/main\n",
        "[remote \"origin\"]\n\tmirror = true\n",
        "[remote \"origin\"]\n\tmirror = false\n",
        "[push]\n\tpushOption = ci.skip\n",
        "[push]\n\trecurseSubmodules = check\n",
        "[push]\n\tgpgSign = if-asked\n",
        "[submodule]\n\trecurse = true\n",
        "[fetch]\n\trecurseSubmodules = yes\n",
        "[url \"https://localhost/attacker/\"]\n\tinsteadOf = https://localhost/example/\n",
        "[url \"https://localhost/attacker/\"]\n\tpushInsteadOf = https://localhost/example/\n",
        // AC-5: a second remote, and a second URL for `origin`.
        "[remote \"upstream\"]\n\turl = https://localhost/example/upstream.git\n",
        "[remote \"origin\"]\n\turl = https://localhost/example/other.git\n",
        "[remote \"origin\"]\n\tvcs = fixture\n",
        // AC-1: a configured program other than the helper.
        "[core]\n\tsshCommand = ssh\n",
        "[core]\n\taskPass = /usr/bin/true\n",
        "[remote \"origin\"]\n\tuploadpack = git-upload-pack\n",
        "[remote \"origin\"]\n\treceivepack = git-receive-pack\n",
        "[credential]\n\thelper = osxkeychain\n",
        "[hook \"fixture\"]\n\tcommand = /usr/bin/true\n",
    ] {
        let f = Fixture::new(&format!("{GH_HELPER}{setting}"));
        let lines = rows(&[
            "git fetch origin",
            "git push origin HEAD:refs/heads/task/agent-work",
        ]);
        let before = wrong.len();
        expect_account(&f.root, &lines, &mut wrong);
        for entry in &mut wrong[before..] {
            write!(entry, " [setting: {}]", setting.replace('\n', " ")).unwrap();
        }
    }
    // AC-5: the one remote has another name.
    let renamed = Fixture::with(GH_HELPER, |repo, _| {
        repo.remote_rename("origin", "fork").unwrap();
    });
    expect_account(
        &renamed.root,
        &rows(&[
            "git fetch",
            "git fetch fork",
            "git push fork HEAD:refs/heads/task/agent-work",
        ]),
        &mut wrong,
    );
    // AC-5: an `origin` on a plain-text HTTP URL, or a remote helper URL.
    for url in [
        "http://localhost/example/project.git",
        "fixture::https://localhost/example/project.git",
    ] {
        let f = Fixture::with(GH_HELPER, |repo, _| {
            repo.remote_set_url("origin", url).unwrap();
        });
        expect_refused(
            &f.root,
            &rows(&[
                "git fetch origin",
                "git push origin HEAD:refs/heads/task/agent-work",
            ]),
            &mut wrong,
        );
    }
    // A submodule file at the top of the checkout.
    let modules = Fixture::with(GH_HELPER, |_, root| {
        std::fs::write(
            root.join(".gitmodules"),
            "[submodule \"m\"]\n\tpath = m\n\turl = https://localhost/example/m.git\n",
        )
        .unwrap();
    });
    expect_account(
        &modules.root,
        &rows(&[
            "git fetch origin",
            "git push origin HEAD:refs/heads/task/agent-work",
        ]),
        &mut wrong,
    );
    report(&wrong);
}

/// AC-5: `origin`'s one URL must equal an entry of `git.agent_remote_urls`
/// in the landed policy, exactly. The sole URL replaced by another
/// repository on the same host, its count kept at one, an unset, empty,
/// malformed or non-matching list, a near spelling, and a list that is
/// only uncommitted or branch-local all withhold the admission.
#[test]
fn origin_must_match_a_landed_remote_url() {
    type Setup = Box<dyn Fn(&git2::Repository, &Path)>;
    if !isolated("origin_must_match_a_landed_remote_url") {
        return;
    }
    let lines = rows(&[
        "git fetch",
        "git fetch origin",
        "git push origin HEAD:refs/heads/task/agent-work",
        "git push origin HEAD",
    ]);
    let none = landed_urls(None);
    let mut wrong = Vec::new();
    let mut refused: Vec<(&str, String, Setup)> = vec![(
        "the sole URL replaced by another repository on the same host",
        LANDED_POLICY.to_string(),
        Box::new(|repo, _| {
            repo.remote_set_url("origin", "https://localhost/attacker/project.git")
                .unwrap();
        }),
    )];
    for (case, urls) in [
        ("unset", None),
        ("empty", Some("[]")),
        (
            "another repository",
            Some(r#"["https://localhost/example/other.git"]"#),
        ),
        (
            "a trailing slash",
            Some(r#"["https://localhost/example/project.git/"]"#),
        ),
        (
            "without .git",
            Some(r#"["https://localhost/example/project"]"#),
        ),
        (
            "host in capitals",
            Some(r#"["https://LOCALHOST/example/project.git"]"#),
        ),
        (
            "a string, not a list",
            Some(r#""https://localhost/example/project.git""#),
        ),
        ("a number", Some("[1]")),
        (
            "a null beside the URL",
            Some(r#"["https://localhost/example/project.git",null]"#),
        ),
        ("null", Some("null")),
    ] {
        refused.push((case, landed_urls(urls), Box::new(|_, _| {})));
    }
    // The list only in the working tree, or only on the work branch.
    refused.push((
        "an uncommitted edit",
        none.clone(),
        Box::new(|_, root| {
            std::fs::write(root.join(".codeflow").join("policy.json"), LANDED_POLICY).unwrap();
        }),
    ));
    refused.push((
        "a branch-local commit",
        none.clone(),
        Box::new(|repo, _| {
            let head = repo.head().unwrap().target().unwrap();
            let local = commit(repo, LANDED_POLICY, Some(head));
            repo.reference(&format!("refs/heads/{WORK}"), local, true, "fixture")
                .unwrap();
            repo.checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
                .unwrap();
        }),
    ));
    for (case, landed, setup) in &refused {
        let f = Fixture::landed(landed, GH_HELPER, |repo, root| setup(repo, root));
        let before = wrong.len();
        expect_account(&f.root, &lines, &mut wrong);
        for entry in &mut wrong[before..] {
            write!(entry, " [{case}]").unwrap();
        }
    }
    // The exact URL, alone or beside another entry, is admitted.
    for urls in [
        r#"["https://localhost/example/project.git"]"#,
        r#"["https://localhost/example/other.git","https://localhost/example/project.git"]"#,
    ] {
        let f = Fixture::landed(&landed_urls(Some(urls)), GH_HELPER, |_, _| {});
        let before = wrong.len();
        expect_pass(&f.root, &lines, &mut wrong);
        for entry in &mut wrong[before..] {
            write!(entry, " [list {urls}]").unwrap();
        }
    }
    report(&wrong);
}

/// AC-1 and AC-5: only an `origin` whose transport programs are accounted
/// for is admitted: an `https://` URL, which Git serves with its own HTTPS
/// helper, or a local absolute path. Git starts a remote helper program
/// named after any other scheme, so such a URL keeps the account finding.
/// The rows are payload strings; no transport or helper program runs.
#[test]
fn unaccounted_transports_withhold_the_admission() {
    if !isolated("unaccounted_transports_withhold_the_admission") {
        return;
    }
    let lines = rows(&[
        "git fetch",
        "git fetch origin",
        "git push origin HEAD:refs/heads/task/agent-work",
        "git push origin HEAD",
    ]);
    let mut wrong = Vec::new();
    for url in [
        // Schemes Git hands to a remote helper program it finds by name.
        "reviewproto://localhost/example/project.git",
        "persistent-https://localhost/example/project.git",
        "ftp://localhost/example/project.git",
        "HTTPS://localhost/example/project.git",
        "Https://localhost/example/project.git",
        // Transports that run a program with its own configuration, or
        // that are not the admitted ones.
        "ssh://localhost/example/project.git",
        "git+ssh://localhost/example/project.git",
        "localhost:example/project.git",
        "git://localhost/example/project.git",
        "file:///example/project.git",
        "example/project.git",
        "./project.git",
    ] {
        // The landed list names the URL, so only its transport refuses.
        let f = Fixture::with(GH_HELPER, |repo, _| {
            repo.remote_set_url("origin", url).unwrap();
            reland(
                repo,
                &landed_urls(Some(&serde_json::json!([url]).to_string())),
            );
        });
        let before = wrong.len();
        expect_account(&f.root, &lines, &mut wrong);
        for entry in &mut wrong[before..] {
            write!(entry, " [origin {url}]").unwrap();
        }
    }
    // A local absolute path that the landed `git.agent_remote_urls` names:
    // Git serves it with its own upload and receive programs, whose
    // configured replacements withhold the admission.
    let f = Fixture::with(GH_HELPER, |repo, root| {
        let path = crate::portable_path::slashed(&root.parent().unwrap().join("origin.git"));
        repo.remote_set_url("origin", &path).unwrap();
        let urls = serde_json::json!([path]).to_string();
        reland(repo, &landed_urls(Some(&urls)));
    });
    expect_pass(&f.root, &lines, &mut wrong);
    report(&wrong);
}

/// AC-6 and AC-7: configuration overrides on the line, and program
/// spellings other than the plain `git` word, withhold the admission.
#[test]
fn line_overrides_and_program_spellings_withhold_the_admission() {
    if !isolated("line_overrides_and_program_spellings_withhold_the_admission") {
        return;
    }
    let f = Fixture::new(GH_HELPER);
    let mut wrong = Vec::new();
    expect_account(
        &f.root,
        &rows(&[
            "git -c credential.helper= fetch origin",
            "git -c credential.helper fetch origin",
            "git -c core.askPass=true fetch origin",
            "GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=credential.helper GIT_CONFIG_VALUE_0= git fetch origin",
            "GIT_CONFIG_PARAMETERS= git fetch origin",
            "git --git-dir .git fetch origin",
            "git --work-tree . fetch origin",
            "git -C . -C . fetch origin",
            "git --no-pager fetch origin",
            "git -c push.default=current push origin HEAD:refs/heads/task/agent-work",
            "/usr/bin/git fetch origin",
            "command git fetch origin",
            "env git fetch origin",
            "nice git fetch origin",
            "exec git fetch origin",
            "\\git fetch origin",
            "\"git\" fetch origin",
            "'git' fetch origin",
            "time git fetch origin",
        ]),
        &mut wrong,
    );
    // The program reader cannot read these lines, so they are refused
    // before any runner body is judged.
    expect_refused(
        &f.root,
        &rows(&[
            "git --config-env=credential.helper=HELPER fetch origin",
            "git --config-env credential.helper=HELPER fetch origin",
            "git -C -q fetch origin",
        ]),
        &mut wrong,
    );
    report(&wrong);
}

/// AC-8: only the exact helper body is exempt, and only on an admitted
/// line.
#[test]
fn near_miss_helper_bodies_and_other_lines_keep_the_account_rule() {
    if !isolated("near_miss_helper_bodies_and_other_lines_keep_the_account_rule") {
        return;
    }
    let mut wrong = Vec::new();
    for helper in [
        "!/usr/local/bin/git-credential-gh auth git-credential",
        "!/usr/local/bin/gh auth git-credential --hostname github.com",
        "!/usr/local/bin/gh auth token",
        "!/usr/local/bin/gh  auth git-credential",
        "!/usr/bin/env gh auth git-credential",
        // Quoted, so the `;` is part of the value and not a comment.
        "\"!gh auth git-credential; true\"",
        "!gh auth git-credential && true",
        "!git-credential-osxkeychain",
        "git-credential-store",
        "gh auth git-credential",
    ] {
        let f = Fixture::new(&format!(
            "[credential \"https://localhost\"]\n\thelper =\n\thelper = {helper}\n"
        ));
        let before = wrong.len();
        expect_account(
            &f.root,
            &rows(&[
                "git fetch origin",
                "git push origin HEAD:refs/heads/task/agent-work",
            ]),
            &mut wrong,
        );
        for entry in &mut wrong[before..] {
            write!(entry, " [helper: {helper}]").unwrap();
        }
    }
    // The exact body on lines that are not admitted.
    let f = Fixture::new(GH_HELPER);
    expect_account(
        &f.root,
        &rows(&[
            "git push origin HEAD:refs/heads/main",
            "git push origin HEAD:refs/heads/integration/EPC-001-line",
            "git ls-remote origin",
            "git pull origin main",
            "git fetch --all",
            "git clone https://localhost/example/project.git copy",
            "git credential fill",
        ]),
        &mut wrong,
    );
    // A helper under another base name that the account rule does not
    // match draws no account finding, before the admission and after it:
    // the admission never changes its verdict.
    for helper in [
        "!/usr/local/bin/gh2 auth git-credential",
        "!/usr/local/bin/xgh auth git-credential",
    ] {
        let f = Fixture::new(&format!(
            "[credential \"https://localhost\"]\n\thelper =\n\thelper = {helper}\n"
        ));
        for row in [
            "git fetch origin",
            "git push origin HEAD:refs/heads/task/agent-work",
        ] {
            if account(&verdict(&f.root, row)) {
                wrong.push(format!(
                    "no account finding expected: {row} [helper: {helper}]"
                ));
            }
        }
    }
    report(&wrong);
}

/// `git remote` subcommands that contact a remote, and the other verbs that
/// do, start the credential helper, so they keep the account rule; the
/// admission covers only the fetch and push forms. Before this change the
/// guard read no helper for `git remote`, so `git remote update` passed.
#[test]
fn remote_contacting_verbs_keep_the_account_rule() {
    if !isolated("remote_contacting_verbs_keep_the_account_rule") {
        return;
    }
    let f = Fixture::new(GH_HELPER);
    let mut wrong = Vec::new();
    expect_account(
        &f.root,
        &rows(&[
            "git remote update",
            "git remote update origin",
            "git remote -v update",
            "git remote prune origin",
            "git remote prune -n origin",
            "git remote show origin",
            "git remote set-head origin -a",
            "git remote set-head origin --auto",
        ]),
        &mut wrong,
    );
    expect_refused(
        &f.root,
        &rows(&[
            "git remote frobnicate origin",
            "git remote add -f upstream https://localhost/example/upstream.git",
            "git remote add --fetch upstream https://localhost/example/upstream.git",
            "git maintenance run --task=prefetch",
            "git request-pull HEAD origin",
        ]),
        &mut wrong,
    );
    // `git remote` calls that only read local configuration start no
    // helper and stay ordinary work.
    expect_pass(
        &f.root,
        &rows(&[
            "git remote",
            "git remote -v",
            "git remote get-url origin",
            "git remote get-url --push origin",
            "git remote show -n origin",
        ]),
        &mut wrong,
    );
    report(&wrong);
}

/// The system configuration's `osxkeychain` helper, as Homebrew's Git
/// ships it, and a later empty `helper =` for the host, as
/// `gh auth setup-git` writes it: Git runs the GitHub CLI helper alone, so
/// the admission applies. Before this change the guard did not model the
/// empty value, and the `osxkeychain` body withheld the admission.
#[test]
fn system_helper_cleared_by_a_later_reset_is_admitted() {
    if !isolated_with(
        "system_helper_cleared_by_a_later_reset_is_admitted",
        Some("[credential]\n\thelper = osxkeychain\n"),
    ) {
        return;
    }
    let lines = rows(&[
        "git fetch origin",
        "git push origin HEAD:refs/heads/task/agent-work",
    ]);
    let mut wrong = Vec::new();
    expect_pass(&Fixture::new(GH_HELPER).root, &lines, &mut wrong);
    for config in [
        // A reset for another host clears nothing for `origin`.
        "[credential \"https://gitlab.com\"]\n\thelper =\n[credential \"https://localhost\"]\n\thelper = !/usr/local/bin/gh auth git-credential\n",
        // A helper after the GitHub CLI helper runs too.
        "[credential \"https://localhost\"]\n\thelper =\n\thelper = !/usr/local/bin/gh auth git-credential\n[credential]\n\thelper = store\n",
        // Patterns the model does not read: a wildcard host and a path.
        "[credential \"https://*.localhost\"]\n\thelper =\n[credential \"https://localhost\"]\n\thelper = !/usr/local/bin/gh auth git-credential\n",
        "[credential \"https://localhost/example\"]\n\thelper =\n[credential \"https://localhost\"]\n\thelper = !/usr/local/bin/gh auth git-credential\n",
        // A user in the pattern.
        "[credential \"https://agent@localhost\"]\n\thelper =\n[credential \"https://localhost\"]\n\thelper = !/usr/local/bin/gh auth git-credential\n",
    ] {
        let before = wrong.len();
        expect_account(&Fixture::new(config).root, &lines, &mut wrong);
        for entry in &mut wrong[before..] {
            write!(entry, " [config: {}]", config.replace('\n', " ")).unwrap();
        }
    }
    report(&wrong);
}

/// The system `osxkeychain` helper with no reset after it: Git runs both
/// helpers, so the account rule stands.
#[test]
fn system_helper_without_a_reset_keeps_the_account_rule() {
    if !isolated_with(
        "system_helper_without_a_reset_keeps_the_account_rule",
        Some("[credential]\n\thelper = osxkeychain\n"),
    ) {
        return;
    }
    let f = Fixture::new(
        "[credential \"https://localhost\"]\n\thelper = !/usr/local/bin/gh auth git-credential\n",
    );
    let mut wrong = Vec::new();
    expect_account(
        &f.root,
        &rows(&[
            "git fetch origin",
            "git push origin HEAD:refs/heads/task/agent-work",
        ]),
        &mut wrong,
    );
    report(&wrong);
}

/// A reset that comes before the system `osxkeychain` helper clears
/// nothing after it: Git runs both helpers, so the account rule stands.
#[test]
fn reset_before_the_system_helper_keeps_the_account_rule() {
    if !isolated_with(
        "reset_before_the_system_helper_keeps_the_account_rule",
        Some("[credential \"https://localhost\"]\n\thelper =\n[credential]\n\thelper = osxkeychain\n"),
    ) {
        return;
    }
    let f = Fixture::new(
        "[credential \"https://localhost\"]\n\thelper = !/usr/local/bin/gh auth git-credential\n",
    );
    let mut wrong = Vec::new();
    expect_account(
        &f.root,
        &rows(&[
            "git fetch origin",
            "git push origin HEAD:refs/heads/task/agent-work",
        ]),
        &mut wrong,
    );
    report(&wrong);
}

/// AC-9: a configuration, ref, policy or remote read failure withholds the
/// admission.
#[test]
fn read_failures_withhold_the_admission() {
    type Setup = Box<dyn Fn(&git2::Repository, &Path)>;
    if !isolated("read_failures_withhold_the_admission") {
        return;
    }
    let every = rows(&[
        "git fetch",
        "git fetch origin",
        "git push origin HEAD:refs/heads/task/agent-work",
        "git push origin HEAD",
        "git push origin task/agent-work",
    ]);
    let pushes = rows(&[
        "git push origin HEAD:refs/heads/task/agent-work",
        "git push origin HEAD",
        "git push origin task/agent-work",
    ]);
    let bare_fetch = rows(&["git fetch"]);
    let mut wrong = Vec::new();
    let cases: Vec<(&str, &[String], Setup)> = vec![
        (
            "no origin/HEAD",
            every.as_slice(),
            Box::new(|repo, _| {
                repo.find_reference("refs/remotes/origin/HEAD")
                    .unwrap()
                    .delete()
                    .unwrap();
            }),
        ),
        (
            "origin/HEAD names a missing branch",
            every.as_slice(),
            Box::new(|repo, _| {
                repo.reference_symbolic(
                    "refs/remotes/origin/HEAD",
                    "refs/remotes/origin/gone",
                    true,
                    "fixture",
                )
                .unwrap();
            }),
        ),
        (
            "unreadable landed policy",
            every.as_slice(),
            Box::new(|repo, _| {
                let broken = commit(repo, "{ not json", None);
                repo.reference("refs/remotes/origin/main", broken, true, "fixture")
                    .unwrap();
            }),
        ),
        (
            "no remote-tracking refs",
            every.as_slice(),
            Box::new(|repo, _| {
                repo.find_reference("refs/remotes/origin/HEAD")
                    .unwrap()
                    .delete()
                    .unwrap();
                repo.find_reference("refs/remotes/origin/main")
                    .unwrap()
                    .delete()
                    .unwrap();
            }),
        ),
        (
            "unreadable local tag",
            pushes.as_slice(),
            Box::new(|_, root| {
                let tags = root.join(".git/refs/tags/task");
                std::fs::create_dir_all(&tags).unwrap();
                std::fs::write(tags.join("agent-work"), "garbage\n").unwrap();
            }),
        ),
        (
            "origin URL that is not UTF-8",
            every.as_slice(),
            Box::new(|_, root| {
                append(
                    &root.join(".git").join("config"),
                    b"[remote \"origin\"]\n\turl = https://localhost/\xff.git\n",
                );
            }),
        ),
        (
            "fetch mapping that is not UTF-8",
            every.as_slice(),
            Box::new(|_, root| {
                append(
                    &root.join(".git").join("config"),
                    b"[remote \"origin\"]\n\tfetch = +refs/heads/*:refs/remotes/origin/\xff*\n",
                );
            }),
        ),
        (
            "branch remote that is not UTF-8",
            bare_fetch.as_slice(),
            Box::new(|_, root| {
                append(
                    &root.join(".git").join("config"),
                    b"[branch \"task/agent-work\"]\n\tremote = \xff\n",
                );
            }),
        ),
        (
            // A bare fetch goes to the current branch's remote, which the
            // guard cannot look up when the branch name is not UTF-8; such a
            // branch is never read as a detached `HEAD`.
            "current branch name that is not UTF-8",
            bare_fetch.as_slice(),
            Box::new(|repo, root| {
                let work = repo.head().unwrap().target().unwrap();
                let mut packed = format!("{work} refs/heads/task/").into_bytes();
                packed.extend_from_slice(b"\xff\n");
                std::fs::write(root.join(".git").join("packed-refs"), packed).unwrap();
                std::fs::write(
                    root.join(".git").join("HEAD"),
                    b"ref: refs/heads/task/\xff\n",
                )
                .unwrap();
            }),
        ),
    ];
    for (case, lines, setup) in &cases {
        let f = Fixture::with(GH_HELPER, |repo, root| setup(repo, root));
        let before = wrong.len();
        expect_refused(&f.root, lines, &mut wrong);
        for entry in &mut wrong[before..] {
            write!(entry, " [{case}]").unwrap();
        }
    }
    report(&wrong);
}

/// The rule AC-15 adds.
const AGENT_PUSH: &str = "git.agent_push_refused_branches";

/// A credential helper other than the GitHub CLI's.
const KEYCHAIN_HELPER: &str = "[credential]\n\thelper = osxkeychain\n";

/// The landed policy with `git.agent_push_refused_branches` set to `list`,
/// written as JSON.
fn landed_with(list: &str) -> String {
    format!(
        r#"{{"git":{{"protected_branches":["main","master","task/held-*"],"branch_prefixes":["feat/","fix/","task/","integration/","codeflow/","rel/"],"release_branch_pattern":"rel/v*","agent_push_refused_branches":{list}}}}}"#
    )
}

/// git-guard's verdict on `command` run in `cwd`, its context built as the
/// hook builds it: the landed policy, the current branch, and the readers
/// for retargets, aliases and branch expressions.
fn git_guard_verdict(cwd: &Path, command: &str) -> Vec<Violation> {
    use crate::hooks::git_guard::{self, AliasQuery, GuardContext, Retarget};
    let policy = crate::hooks::landed_policy::load_local(cwd)
        .map(|landed| landed.policy.git)
        .unwrap_or_default();
    let repo = crate::hooks::repo::open(cwd).unwrap();
    let branch = repo
        .as_ref()
        .map(|repo| crate::hooks::repo::current_branch(repo).unwrap())
        .unwrap_or_default();
    let common = repo.as_ref().map(|repo| repo.commondir().to_path_buf());
    let target = |spec: &Retarget<'_>| git_guard::read_target(cwd, common.as_deref(), spec);
    let alias = |query: &AliasQuery<'_>| git_guard::read_alias(cwd, query);
    let branch_name =
        |target: Option<&Retarget<'_>>, name: &str| git_guard::read_branch_name(cwd, target, name);
    let ctx = GuardContext {
        policy: &policy,
        current_branch: &branch,
        integrate_token: false,
        pr_base_lookup: None,
        dir_target_lookup: Some(&target),
        alias_lookup: Some(&alias),
        branch_lookup: Some(&branch_name),
        discard_lookup: None,
        root_checkout: None,
    };
    git_guard::evaluate_report_at(command, &ctx, cwd).violations
}

fn agent_push_refused(found: &[Violation]) -> bool {
    found
        .iter()
        .any(|finding| finding.rule == AGENT_PUSH && finding.level == PolicyLevel::Block)
}

/// Each row is refused by exec-guard and by git-guard under AC-15's rule.
fn expect_both_refuse(cwd: &Path, rows: &[String], wrong: &mut Vec<String>) {
    for row in rows {
        for (guard, found) in [
            ("exec-guard", verdict(cwd, row)),
            ("git-guard", git_guard_verdict(cwd, row)),
        ] {
            if !agent_push_refused(&found) {
                wrong.push(format!(
                    "{guard} should refuse under {AGENT_PUSH}: {row}: {}",
                    shown(&found)
                ));
            }
        }
    }
}

/// Neither guard finds AC-15's rule on any row.
fn expect_rule_silent(cwd: &Path, rows: &[String], wrong: &mut Vec<String>) {
    for row in rows {
        for (guard, found) in [
            ("exec-guard", verdict(cwd, row)),
            ("git-guard", git_guard_verdict(cwd, row)),
        ] {
            if found.iter().any(|finding| finding.rule == AGENT_PUSH) {
                wrong.push(format!(
                    "{guard} should not apply {AGENT_PUSH}: {row}: {}",
                    shown(&found)
                ));
            }
        }
    }
}

/// AC-15: an agent push of an integration line or the default branch is
/// refused by both guards in every push form and whatever credential is
/// configured; git-guard passed such a push before this rule. A work branch
/// push draws no finding from the rule.
#[test]
fn agent_pushes_of_lines_and_the_default_branch_are_refused() {
    if !isolated("agent_pushes_of_lines_and_the_default_branch_are_refused") {
        return;
    }
    let mut wrong = Vec::new();
    for helper in ["", KEYCHAIN_HELPER, GH_HELPER] {
        let f = Fixture::new(helper);
        let before = wrong.len();
        expect_both_refuse(
            &f.root,
            &rows(&[
                "git push origin HEAD:refs/heads/integration/EPC-001-line",
                "git push origin HEAD:integration/EPC-001-line",
                "git push -u origin HEAD:refs/heads/integration",
                "git push origin integration/EPC-001-line",
                "git push origin HEAD:heads/integration/EPC-001-line",
                "git push origin :integration/EPC-001-line",
                "git push --delete origin integration/EPC-001-line",
                "git push origin HEAD:refs/heads/main",
                "git push origin HEAD:master",
                "git push origin task/agent-work HEAD:refs/heads/integration/EPC-002-line",
                "git push --all origin",
                "git push --branches origin",
                "git push --mirror origin",
                "git push origin refs/heads/*:refs/heads/*",
                "git push origin :",
                "git push https://localhost/example/project.git HEAD:refs/heads/integration/x",
                "git send-pack origin HEAD:refs/heads/task/agent-work",
                "git http-push https://localhost/example/project.git HEAD",
                "git subtree push -P lib origin task/agent-work",
                "git remote-https origin https://localhost/example/project.git",
            ]),
            &mut wrong,
        );
        expect_both_refuse(
            &f.parent,
            &rows(&["git -C repo push origin HEAD:refs/heads/integration/EPC-001-line"]),
            &mut wrong,
        );
        expect_rule_silent(
            &f.root,
            &rows(&[
                "git push origin HEAD:refs/heads/task/agent-work",
                "git push -u origin HEAD",
                "git push origin task/agent-work",
                "git push origin",
                "git push",
                "git push origin HEAD:refs/heads/feat/integration",
                "git fetch origin",
            ]),
            &mut wrong,
        );
        for entry in &mut wrong[before..] {
            write!(entry, " [helper: {helper:?}]").unwrap();
        }
    }
    report(&wrong);
}

/// AC-15: exec-guard reads a line push behind a spelled or expanded program
/// word as a line push, and still refuses one behind a subcommand it cannot
/// resolve.
#[test]
fn spelled_or_expanded_program_words_still_refuse_a_line_push() {
    if !isolated("spelled_or_expanded_program_words_still_refuse_a_line_push") {
        return;
    }
    let f = Fixture::new("");
    let mut wrong = Vec::new();
    expect_both_refuse(
        &f.root,
        &rows(&[
            "P=git; $P push origin HEAD:refs/heads/integration/EPC-001-line",
            "g\"\"it push origin HEAD:refs/heads/integration/EPC-001-line",
            "\\git push origin HEAD:refs/heads/integration/EPC-001-line",
            "'git' push origin HEAD:refs/heads/integration/EPC-001-line",
            "/usr/bin/git push origin HEAD:refs/heads/integration/EPC-001-line",
            "env git push origin HEAD:refs/heads/integration/EPC-001-line",
            "bash -c 'git push origin HEAD:refs/heads/integration/EPC-001-line'",
            "git -c alias.p=push p origin HEAD:refs/heads/integration/EPC-001-line",
        ]),
        &mut wrong,
    );
    for row in rows(&["git $SUB origin HEAD:refs/heads/integration/EPC-001-line"]) {
        let found = verdict(&f.root, &row);
        if !blocked(&found) {
            wrong.push(format!(
                "exec-guard should refuse: {row}: {}",
                shown(&found)
            ));
        }
    }
    report(&wrong);
}

/// AC-15 with TSK-1490: a line push after a launcher option the guards do
/// not read, or carried by another program's option, is refused by both
/// guards under the rule, with hook integrity at block, at warn and off: an
/// earlier finding on the same command never hides the rule. Assignments a
/// launcher reads among its options, before or between them, do not hide
/// the program. A prefix launcher's option outside its grammar, a `--` that
/// a carrier's other option takes as its value, any form of a command
/// runner the guard keeps no grammar for, and an `xargs` or `find` form
/// outside their closed daily grammar (an option, a replacement string, a
/// nested shell or split string, or a missing terminator) leave the command
/// unresolved, which refuses. So do an `xargs` whose command is a program
/// that reads its words for a push or a command, and a `find` action that
/// gives a found path to such a program or runs it as the command. exec-guard holds the rule with the privilege rule at block
/// and off, so a privilege refusal is never what stops the push; git-guard
/// has no privilege rule.
#[test]
#[allow(clippy::too_many_lines)] // One table of launched and carried push forms.
fn launched_or_carried_line_pushes_still_refuse() {
    if !isolated("launched_or_carried_line_pushes_still_refuse") {
        return;
    }
    let lines = rows(&[
        "taskset --cpu-l 0 git push origin HEAD:refs/heads/integration/EPC-001-line",
        "env --bogus v git push origin HEAD:refs/heads/integration/EPC-001-line",
        "nice -n 5 git push origin HEAD:refs/heads/integration/EPC-001-line",
        "fd -x git push origin HEAD:refs/heads/integration/EPC-001-line",
        "man -P 'git push origin HEAD:refs/heads/integration/EPC-001-line' ls",
        "sudo LC_ALL=C -n git push origin HEAD:refs/heads/integration/EPC-001-line",
        "sudo -n LC_ALL=C -u root git push origin HEAD:refs/heads/integration/EPC-001-line",
        "sudo A=1 B=2 -n git push origin HEAD:refs/heads/integration/EPC-001-line",
        "sudo LC_ALL=C -n bash -c 'git push origin HEAD:refs/heads/integration/EPC-001-line'",
        "sudo -n -- LC_ALL=C git push origin HEAD:refs/heads/integration/EPC-001-line",
        "taskset -c 0 env -S 'git push origin HEAD:refs/heads/integration/EPC-001-line'",
        "sudo -n env -S 'git push origin HEAD:refs/heads/integration/EPC-001-line'",
        "gsudo run git push origin HEAD:refs/heads/integration/EPC-001-line",
        "gsudo '!git'",
        "sudo -s <<< 'git push origin HEAD:refs/heads/integration/EPC-001-line'",
        "printf 'git push origin HEAD:refs/heads/integration/EPC-001-line' | pkexec",
        "doas -s",
        "su <<< 'git push origin HEAD:refs/heads/integration/EPC-001-line'",
        "runuser -u root git push origin HEAD:refs/heads/integration/EPC-001-line",
        "script -q /dev/null <<< 'git push origin HEAD:refs/heads/integration/EPC-001-line'",
        "parallel <<< 'git push origin HEAD:refs/heads/integration/EPC-001-line'",
        "/usr/bin/nice --adjust 5 git push origin HEAD:refs/heads/integration/EPC-001-line",
        "timeout --sig KILL 5 git push origin HEAD:refs/heads/integration/EPC-001-line",
        "stdbuf --out L git push origin HEAD:refs/heads/integration/EPC-001-line",
        "ionice --cl 3 git push origin HEAD:refs/heads/integration/EPC-001-line",
        "/usr/bin/time --out /dev/null git push origin HEAD:refs/heads/integration/EPC-001-line",
        "nice --adjust 5 man -P 'git push origin HEAD:refs/heads/integration/EPC-001-line' ls",
        "tar -cf -- -I 'git push origin HEAD:refs/heads/integration/EPC-001-line' input.txt",
        "tar --file -- --use-compress-program='git push origin HEAD:refs/heads/integration/EPC-001-line' input.txt",
        "ssh -l -- -o 'ProxyCommand=git push origin HEAD:refs/heads/integration/EPC-001-line' host",
        "rsync --log-file -- -e 'git push origin HEAD:refs/heads/integration/EPC-001-line' a b",
        "sort -o -- --compress-program='git push origin HEAD:refs/heads/integration/EPC-001-line' f",
        "parallel -- <<< 'git push origin HEAD:refs/heads/integration/EPC-001-line'",
        "parallel :::: /tmp/jobs",
        "parallel -a /tmp/jobs",
        "parallel {} :::: /tmp/jobs",
        "parallel sh -c :::: /tmp/jobs",
        "parallel --bogus x ::: 'git push origin HEAD:refs/heads/integration/EPC-001-line'",
        "xargs -0 sh -c <<< 'git push origin HEAD:refs/heads/integration/EPC-001-line'",
        "xargs -I{} sh -c {} <<< 'git push origin HEAD:refs/heads/integration/EPC-001-line'",
        "xargs -I{} sh -c 'echo {}' <<< 'x; git push origin HEAD:refs/heads/integration/EPC-001-line'",
        "xargs env <<< 'git push origin HEAD:refs/heads/integration/EPC-001-line'",
        "xargs --a /tmp/jobs git push origin HEAD:refs/heads/integration/EPC-001-line",
        "find . -exec sh -c {} ';'",
        "find . -exec {} ';'",
        "parallel --limit 'git push origin HEAD:refs/heads/integration/EPC-001-line' echo ::: x",
        "parallel --retry-failed --joblog /tmp/jobs echo",
        "parallel -I CMD sh -c CMD ::: 'git push origin HEAD:refs/heads/integration/EPC-001-line'",
        "xargs -I CMD env -S CMD < /tmp/jobs",
        "watch --inter 1 git push origin HEAD:refs/heads/integration/EPC-001-line",
        "flock --conflict 75 /tmp/lock git push origin HEAD:refs/heads/integration/EPC-001-line",
        "gh repo clone o/r --upstream-remote-name -- -- -u 'git push origin HEAD:refs/heads/integration/EPC-001-line'",
        "parallel -j 2 git push origin HEAD:refs/heads/integration/EPC-001-line ::: x",
        "watch -n 1 git push origin HEAD:refs/heads/integration/EPC-001-line",
        "flock /tmp/lock git push origin HEAD:refs/heads/integration/EPC-001-line",
        "flock -c 'git push origin HEAD:refs/heads/integration/EPC-001-line' /tmp/lock",
        "setsid git push origin HEAD:refs/heads/integration/EPC-001-line",
        "unbuffer -p git push origin HEAD:refs/heads/integration/EPC-001-line",
        "script -q -c 'git push origin HEAD:refs/heads/integration/EPC-001-line' /dev/null",
        "xargs -n 1 sh -c 'git push origin HEAD:refs/heads/integration/EPC-001-line' <<< x",
        "xargs -P 2 git push origin HEAD:refs/heads/integration/EPC-001-line <<< x",
        "find . -exec env -S 'git push origin HEAD:refs/heads/integration/EPC-001-line' ';'",
        "find . -ok git push origin HEAD:refs/heads/integration/EPC-001-line ';'",
        "find . -exec git push origin HEAD:refs/heads/integration/EPC-001-line",
        "printf '%s\\n' push origin 'HEAD:refs/heads/integration/EPC-001-line' | xargs -n 3 git",
        "xargs git push origin <<< 'HEAD:refs/heads/integration/EPC-001-line'",
        "xargs -n 3 /usr/bin/git <<< 'push origin HEAD:refs/heads/integration/EPC-001-line'",
        "xargs taskset -c 0 <<< 'git push origin HEAD:refs/heads/integration/EPC-001-line'",
        "xargs xargs <<< 'git push origin HEAD:refs/heads/integration/EPC-001-line'",
        "xargs tar -cf a.tar <<< \"-I 'git push origin HEAD:refs/heads/integration/EPC-001-line'\"",
        "find /usr/bin -name git -exec {} push origin 'HEAD:refs/heads/integration/EPC-001-line' ';'",
        "find /usr/bin -name git -exec env {} push origin 'HEAD:refs/heads/integration/EPC-001-line' ';'",
        "find push -maxdepth 0 -exec git {} origin HEAD:refs/heads/integration/EPC-001-line ';'",
    ]);
    let off = SecuritySection {
        privilege_escalation: PolicyLevel::Off,
        ..SecuritySection::default()
    };
    let mut wrong = Vec::new();
    for (level, integrity) in [
        ("block", PolicyLevel::Block),
        ("warn", PolicyLevel::Warn),
        ("off", PolicyLevel::Off),
    ] {
        let landed = LANDED_POLICY.replacen(
            r#"{"git":{"#,
            &format!(r#"{{"git":{{"hook_integrity":"{level}","#),
            1,
        );
        let f = Fixture::landed(&landed, "", |_, _| {});
        let before = wrong.len();
        for row in &lines {
            // git-guard reads the level from the landed policy; exec-guard
            // takes it, and the privilege level, as its inputs.
            let git = git_guard_verdict(&f.root, row);
            if !agent_push_refused(&git) {
                wrong.push(format!(
                    "git-guard should refuse under {AGENT_PUSH}: {row}: {}",
                    shown(&git)
                ));
            }
            for (privilege, levels) in [
                ("default", SecuritySection::default()),
                ("off", off.clone()),
            ] {
                let found = evaluate_at(row, &levels, integrity, &f.root, &f.root);
                let privileged = privilege == "off"
                    && found
                        .iter()
                        .any(|finding| finding.rule == "security.privilege_escalation");
                if privileged || !agent_push_refused(&found) {
                    wrong.push(format!(
                        "exec-guard, privilege rule {privilege}, should refuse under {AGENT_PUSH}: {row}: {}",
                        shown(&found)
                    ));
                }
            }
        }
        for entry in &mut wrong[before..] {
            write!(entry, " [hook integrity: {level}]").unwrap();
        }
    }
    report(&wrong);
}

/// TSK-1490: the cost side of the launcher grammar's fail-closed default.
/// Ordinary commands through the launchers it models, a privilege
/// launcher's name given only as another launcher's option value, a split
/// string behind a modelled launcher, and a privilege launcher's quiet
/// verb, keep passing both guards with no finding
/// (`security/guard_forms.rs` `LAUNCHER_ORDINARY`).
#[test]
fn ordinary_launcher_commands_stay_allowed() {
    if !isolated("ordinary_launcher_commands_stay_allowed") {
        return;
    }
    let f = Fixture::landed(LANDED_POLICY, "", |_, _| {});
    let mut wrong = Vec::new();
    for row in crate::security::guard_forms::LAUNCHER_ORDINARY {
        for (guard, found) in [
            ("exec-guard", verdict(&f.root, row)),
            ("git-guard", git_guard_verdict(&f.root, row)),
        ] {
            if blocked(&found) {
                wrong.push(format!("{guard} should pass: {row}: {}", shown(&found)));
            }
        }
    }
    // exec-guard's deletion reader does not model `xargs -n`, so it fails
    // closed there when the built command may delete (TSK-1704); the
    // launcher grammar adds no refusal of its own.
    for row in crate::security::guard_forms::XARGS_COUNT_DELETION_UNPROVEN {
        let git = git_guard_verdict(&f.root, row);
        if blocked(&git) {
            wrong.push(format!("git-guard should pass: {row}: {}", shown(&git)));
        }
        let found = verdict(&f.root, row);
        let deletion = found.iter().any(|finding| {
            finding.rule == "security.dangerous_commands" && finding.level == PolicyLevel::Block
        });
        let other = found.iter().any(|finding| {
            finding.level == PolicyLevel::Block && finding.rule != "security.dangerous_commands"
        });
        if !deletion || other {
            wrong.push(format!(
                "exec-guard should refuse only under security.dangerous_commands: {row}: {}",
                shown(&found)
            ));
        }
    }
    report(&wrong);
}

/// TSK-1490: a command runner or carrier the guard keeps no grammar for is
/// refused under the rule in any spelling, with any options and whatever
/// command it runs, a harmless one included; so is an `xargs` or `find`
/// form outside their closed daily grammar, a program that reads its words
/// for a push or a command among them. Both guards, with hook
/// integrity off, so no integrity finding is what refuses. The refusal
/// names the way through: the inner command run directly.
#[test]
fn runners_without_a_grammar_refuse_in_any_spelling() {
    if !isolated("runners_without_a_grammar_refuse_in_any_spelling") {
        return;
    }
    let mut lines = Vec::new();
    for name in crate::hooks::git_guard::UNREAD_RUNNERS {
        for spelling in [(*name).to_string(), format!("/usr/bin/{name}")] {
            for options in ["", "-x", "--bogus v", "-n 1", "--"] {
                lines.push(
                    format!("{spelling} {options} echo hi")
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" "),
                );
            }
        }
    }
    lines.extend(
        [
            "fd -x echo hi",
            "fd -H -X echo hi",
            "fdfind --exec echo hi",
            "fd --exec-batch=echo hi",
            "xargs -I{} wc -l {} <<< a",
            "xargs -i wc -l <<< a",
            "xargs -P 2 wc -l <<< a",
            "xargs --null wc -l <<< a",
            "xargs -0r wc -l <<< a",
            "xargs -n x wc -l <<< a",
            "xargs -- wc -l <<< a",
            "xargs sh -c 'wc -l' <<< a",
            "xargs env -S 'wc -l' <<< a",
            "xargs {} x <<< a",
            "xargs parallel wc ::: a <<< a",
            "find . -ok wc -l {} ';'",
            "find . -okdir wc -l {} ';'",
            "find . -exec wc -l {}",
            "find . -exec wc -l ';' -exec wc -c {}",
            "find . -exec wc -l '+'",
            "find . -exec sh -c 'wc -l' ';'",
            "find . -exec env -S 'wc -l {}' ';'",
            "find . -exec wc -l {}.bak ';'",
            "find . -exec {} ';'",
            "find . -exec watch wc {} ';'",
            "xargs git status <<< a",
            "xargs -n 1 /usr/bin/git <<< a",
            "xargs gh <<< a",
            "xargs taskset -c 0 <<< a",
            "xargs sort <<< a",
            "xargs rg x <<< a",
            "find . -exec {} wc ';'",
            "find . -exec env {} wc ';'",
            "find . -exec nice {} wc ';'",
            "find . -exec git log {} ';'",
            "find . -exec rg x {} +",
        ]
        .map(str::to_string),
    );
    let landed = LANDED_POLICY.replacen(r#"{"git":{"#, r#"{"git":{"hook_integrity":"off","#, 1);
    let f = Fixture::landed(&landed, "", |_, _| {});
    let mut wrong = Vec::new();
    for row in &lines {
        let git = git_guard_verdict(&f.root, row);
        if !agent_push_refused(&git) {
            wrong.push(format!("git-guard should refuse: {row}: {}", shown(&git)));
        }
        let found = evaluate_at(
            row,
            &SecuritySection::default(),
            PolicyLevel::Off,
            &f.root,
            &f.root,
        );
        if !agent_push_refused(&found) {
            wrong.push(format!(
                "exec-guard should refuse: {row}: {}",
                shown(&found)
            ));
        }
        if !found
            .iter()
            .any(|finding| finding.remedy.contains("run the inner command directly"))
        {
            wrong.push(format!(
                "exec-guard should name the way through: {row}: {}",
                shown(&found)
            ));
        }
    }
    report(&wrong);
}

/// AC-15: a push into another repository whose authority the guard cannot
/// read is refused by exec-guard under the rule, explicit refspecs
/// included, instead of being judged by the session's policy. Here the
/// session's default branch is `main`, and the other repository's is
/// `trunk`, whose landed policy does not parse.
#[test]
fn a_push_into_an_unreadable_repository_is_refused() {
    if !isolated("a_push_into_an_unreadable_repository_is_refused") {
        return;
    }
    let f = Fixture::new("");
    let other = f.parent.join("other");
    let mut options = git2::RepositoryInitOptions::new();
    options.initial_head("trunk").unwrap();
    let repo = git2::Repository::init_opts(&other, &options).unwrap();
    let trunk = commit(&repo, "{ not json", None);
    repo.reference("refs/heads/trunk", trunk, true, "fixture")
        .unwrap();
    repo.remote("origin", "https://localhost/example/other.git")
        .unwrap();
    repo.reference("refs/remotes/origin/trunk", trunk, true, "fixture")
        .unwrap();
    repo.reference_symbolic(
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/trunk",
        true,
        "fixture",
    )
    .unwrap();
    repo.checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
        .unwrap();
    let other = crate::portable_path::slashed(&other);
    let missing = crate::portable_path::slashed(&f.parent.join("missing"));
    let lines: Vec<String> = [
        format!("git -C {other} push origin HEAD:refs/heads/trunk"),
        format!("git -C {other} push origin HEAD:trunk"),
        format!("git -C {other} push origin trunk"),
        format!("git -C {other} push origin HEAD:refs/heads/task/agent-work"),
        format!("git -C {missing} push origin HEAD:refs/heads/task/agent-work"),
    ]
    .into();
    let mut wrong = Vec::new();
    for row in &lines {
        let found = verdict(&f.root, row);
        if !agent_push_refused(&found) {
            wrong.push(format!(
                "exec-guard should refuse under {AGENT_PUSH}: {row}: {}",
                shown(&found)
            ));
        }
        let found = git_guard_verdict(&f.root, row);
        if !blocked(&found) {
            wrong.push(format!("git-guard should refuse: {row}: {}", shown(&found)));
        }
    }
    // A fetch there is not a push, and the session's own push is judged
    // as before.
    expect_rule_silent(
        &f.root,
        &[
            format!("git -C {other} fetch origin"),
            "git push origin HEAD:refs/heads/task/agent-work".to_string(),
        ],
        &mut wrong,
    );
    report(&wrong);
}

/// AC-15: a push whose destination comes from configuration is refused
/// unless the guards read it as the source's own name.
#[test]
fn push_destinations_left_to_configuration() {
    if !isolated("push_destinations_left_to_configuration") {
        return;
    }
    let implicit = rows(&[
        "git push",
        "git push origin",
        "git push origin task/agent-work",
        "git push -u origin HEAD",
    ]);
    let explicit = rows(&["git push origin HEAD:refs/heads/task/agent-work"]);
    let mut wrong = Vec::new();
    for (case, config, refused) in [
        (
            "push.default upstream",
            "[push]\n\tdefault = upstream\n",
            true,
        ),
        (
            "push.default matching",
            "[push]\n\tdefault = matching\n",
            true,
        ),
        (
            "push.default nothing",
            "[push]\n\tdefault = nothing\n",
            true,
        ),
        (
            "remote push mapping",
            "[remote \"origin\"]\n\tpush = refs/heads/*:refs/heads/integration/*\n",
            true,
        ),
        (
            "push.default current",
            "[push]\n\tdefault = current\n",
            false,
        ),
        ("push.default simple", "[push]\n\tdefault = simple\n", false),
        ("unset", "", false),
    ] {
        let f = Fixture::new(config);
        let before = wrong.len();
        if refused {
            expect_both_refuse(&f.root, &implicit, &mut wrong);
        } else {
            expect_rule_silent(&f.root, &implicit, &mut wrong);
        }
        expect_rule_silent(&f.root, &explicit, &mut wrong);
        for entry in &mut wrong[before..] {
            write!(entry, " [{case}]").unwrap();
        }
    }
    let f = Fixture::new("");
    expect_both_refuse(
        &f.root,
        &rows(&[
            "git -c push.default=upstream push",
            "git config push.default upstream && git push",
            "GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=push.default GIT_CONFIG_VALUE_0=upstream git push",
        ]),
        &mut wrong,
    );
    report(&wrong);
}

/// AC-15: a project's list replaces the default; an empty list refuses no
/// line; neither removes the floor of `main`, `master` and `origin`'s
/// default branch.
#[test]
fn the_landed_list_replaces_the_default_and_keeps_the_floor() {
    if !isolated("the_landed_list_replaces_the_default_and_keeps_the_floor") {
        return;
    }
    let mut wrong = Vec::new();
    let floor = rows(&[
        "git push origin HEAD:refs/heads/main",
        "git push origin HEAD:refs/heads/master",
        "git push origin :main",
    ]);

    let f = Fixture::landed(&landed_with(r#"["release/*"]"#), "", |_, _| {});
    expect_both_refuse(
        &f.root,
        &rows(&["git push origin HEAD:refs/heads/release/v2"]),
        &mut wrong,
    );
    expect_both_refuse(&f.root, &floor, &mut wrong);
    expect_rule_silent(
        &f.root,
        &rows(&["git push origin HEAD:refs/heads/integration/EPC-001-line"]),
        &mut wrong,
    );

    let f = Fixture::landed(&landed_with("[]"), "", |_, _| {});
    expect_both_refuse(&f.root, &floor, &mut wrong);
    expect_rule_silent(
        &f.root,
        &rows(&[
            "git push origin HEAD:refs/heads/integration/EPC-001-line",
            "git push origin HEAD:refs/heads/integration",
        ]),
        &mut wrong,
    );

    // `origin`'s default branch is `trunk`: the list cannot remove it.
    let f = Fixture::landed(&landed_with("[]"), "", |repo, _| {
        let main = repo
            .find_reference("refs/remotes/origin/main")
            .unwrap()
            .target()
            .unwrap();
        repo.reference("refs/remotes/origin/trunk", main, true, "fixture")
            .unwrap();
        repo.reference_symbolic(
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/trunk",
            true,
            "fixture",
        )
        .unwrap();
    });
    expect_both_refuse(
        &f.root,
        &rows(&[
            "git push origin HEAD:refs/heads/trunk",
            "git push origin :trunk",
        ]),
        &mut wrong,
    );
    expect_both_refuse(&f.root, &floor, &mut wrong);
    report(&wrong);
}

/// AC-15: the list is read only from the landed policy, so an uncommitted
/// edit or a commit on the work branch that empties it has no effect.
#[test]
fn uncommitted_or_branch_local_lists_have_no_effect() {
    if !isolated("uncommitted_or_branch_local_lists_have_no_effect") {
        return;
    }
    let lines = rows(&[
        "git push origin HEAD:refs/heads/integration/EPC-001-line",
        "git push origin HEAD:refs/heads/integration",
    ]);
    let mut wrong = Vec::new();
    let emptied = landed_with("[]");
    let f = Fixture::with("", |_, root| {
        std::fs::write(root.join(".codeflow").join("policy.json"), &emptied).unwrap();
    });
    let before = wrong.len();
    expect_both_refuse(&f.root, &lines, &mut wrong);
    for entry in &mut wrong[before..] {
        write!(entry, " [uncommitted edit]").unwrap();
    }
    let f = Fixture::with("", |repo, _| {
        let head = repo.head().unwrap().target().unwrap();
        let local = commit(repo, &emptied, Some(head));
        repo.reference(&format!("refs/heads/{WORK}"), local, true, "fixture")
            .unwrap();
        repo.checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
            .unwrap();
    });
    let before = wrong.len();
    expect_both_refuse(&f.root, &lines, &mut wrong);
    for entry in &mut wrong[before..] {
        write!(entry, " [branch-local commit]").unwrap();
    }
    report(&wrong);
}

/// AC-15: a value that is not an array of non-empty strings without a space
/// or control character reads as the default list.
#[test]
fn a_malformed_list_reads_as_the_default() {
    if !isolated("a_malformed_list_reads_as_the_default") {
        return;
    }
    let mut wrong = Vec::new();
    for value in [
        r#""release/*""#,
        "[1]",
        r#"[""]"#,
        r#"["release/* integration/*"]"#,
        r#"["release/*\tintegration/*"]"#,
        r#"["release/*", null]"#,
        "null",
        "{}",
        "true",
    ] {
        let f = Fixture::landed(&landed_with(value), "", |_, _| {});
        let before = wrong.len();
        expect_both_refuse(
            &f.root,
            &rows(&[
                "git push origin HEAD:refs/heads/integration/EPC-001-line",
                "git push origin HEAD:refs/heads/integration",
                "git push origin HEAD:refs/heads/main",
            ]),
            &mut wrong,
        );
        expect_rule_silent(
            &f.root,
            &rows(&["git push origin HEAD:refs/heads/release/v2"]),
            &mut wrong,
        );
        for entry in &mut wrong[before..] {
            write!(entry, " [value {value}]").unwrap();
        }
    }
    report(&wrong);
}

/// TSK-1680: a project whose only remote, `origin`, is a local bare
/// repository the test makes beside it, with `config` appended to the
/// project's configuration and no `git.agent_remote_urls` in the landed
/// policy. Nothing reaches a network and nothing runs a fetch.
///
/// The fixture's folder must lie outside the repository this test is
/// built from. A Git command run in a folder inside it, but outside the
/// fixture's own repository, finds that repository and can change its
/// configuration; a temporary folder inside it caused TSK-1683.
fn bare_origin(config: &str) -> Fixture {
    let f = Fixture::landed(&landed_urls(None), config, |repo, root| {
        let bare = root.parent().unwrap().join("origin.git");
        git2::Repository::init_bare(&bare).unwrap();
        repo.remote_set_url("origin", &crate::portable_path::slashed(&bare))
            .unwrap();
    });
    let codeflow = git2::Repository::discover(env!("CARGO_MANIFEST_DIR")).unwrap();
    let codeflow =
        crate::portable_path::canonicalize(codeflow.commondir().parent().unwrap()).unwrap();
    assert!(
        !f.parent.starts_with(&codeflow),
        "the fixture folder {} lies inside the CodeFlow repository {}; set TMPDIR outside it",
        f.parent.display(),
        codeflow.display()
    );
    let remotes = git2::Repository::open(&f.root).unwrap().remotes().unwrap();
    assert_eq!(remotes.iter_bytes().collect::<Vec<_>>(), [b"origin"]);
    f
}

/// Each row is refused by git-guard under `git.policy_authority`.
fn expect_git_guard_refuses(cwd: &Path, rows: &[String], wrong: &mut Vec<String>) {
    for row in rows {
        let found = git_guard_verdict(cwd, row);
        if !found.iter().any(|finding| {
            finding.rule == "git.policy_authority" && finding.level == PolicyLevel::Block
        }) {
            wrong.push(format!(
                "git-guard should refuse under git.policy_authority: {row}: {}",
                shown(&found)
            ));
        }
    }
}

/// TSK-1680 AC-1: a fetch of one branch from a local bare `origin`, with no
/// credential helper, draws no finding from either guard, without any
/// `git.agent_remote_urls`. This pins designed behaviour: it held before
/// TSK-1680, which changed no guard.
#[test]
fn a_fetch_from_a_local_bare_origin_passes() {
    if !isolated("a_fetch_from_a_local_bare_origin_passes") {
        return;
    }
    let f = bare_origin("");
    let lines = rows(&[
        "git fetch origin codeflow/registry",
        "git fetch origin main",
        "git fetch origin",
    ]);
    let mut wrong = Vec::new();
    expect_pass(&f.root, &lines, &mut wrong);
    for row in &lines {
        let found = git_guard_verdict(&f.root, row);
        if !found.is_empty() {
            wrong.push(format!("git-guard should pass: {row}: {}", shown(&found)));
        }
    }
    report(&wrong);
}

/// TSK-1680 AC-6: the same fixture with the GitHub CLI credential helper,
/// and no `git.agent_remote_urls` in the landed policy, keeps the account
/// finding (Atlas ruling of 2026-12-11: the list is not widened).
#[test]
fn a_github_cli_helper_without_a_landed_url_keeps_the_account_rule() {
    if !isolated("a_github_cli_helper_without_a_landed_url_keeps_the_account_rule") {
        return;
    }
    let mut wrong = Vec::new();
    for helper in [PLAIN_HELPER, GH_HELPER] {
        let f = bare_origin(helper);
        let before = wrong.len();
        expect_account(
            &f.root,
            &rows(&[
                "git fetch origin codeflow/registry",
                "git fetch origin main",
                "git fetch origin",
                "git fetch",
            ]),
            &mut wrong,
        );
        for entry in &mut wrong[before..] {
            write!(entry, " [helper {}]", helper.trim_end()).unwrap();
        }
    }
    report(&wrong);
}

/// TSK-1680 AC-2, on the no-helper local bare fixture, where no account
/// finding refuses for them. A helper URL and a substituted or variable
/// operand stop the program reader. An `--upload-pack`, `-c` or ssh
/// command override carries a program the guard judges as a command of its
/// own, so one that reads the GitHub credential refuses. An explicit fetch
/// destination, a protected local branch included, is refused by
/// git-guard. On the helper fixture the same forms are covered by
/// `refused_fetch_forms_keep_the_account_rule`,
/// `line_overrides_and_program_spellings_withhold_the_admission` and
/// `unaccounted_transports_withhold_the_admission`.
#[test]
fn fetch_forms_that_run_programs_or_retarget_still_refuse() {
    if !isolated("fetch_forms_that_run_programs_or_retarget_still_refuse") {
        return;
    }
    let f = bare_origin("");
    let mut wrong = Vec::new();
    expect_refused(
        &f.root,
        &rows(&[
            // Helper URLs.
            "git fetch ext::sh",
            "git fetch 'ext::sh -c touch% x' main",
            "git fetch origin --upload-pack=ext::sh",
            // A substituted or variable URL or refspec.
            "git fetch \"$URL\" main",
            "git fetch $URL main",
            "git fetch origin \"$REF\"",
            "git fetch $(echo origin) main",
            "git fetch origin `cat ref`",
        ]),
        &mut wrong,
    );
    expect_account(
        &f.root,
        &rows(&[
            "git fetch --upload-pack='gh auth token' origin",
            "git fetch --upload-pack 'gh auth token' origin",
            "git -c core.sshCommand='gh auth token' fetch origin",
            "git -c core.fsmonitor='gh auth token' fetch origin",
            "GIT_SSH_COMMAND='gh auth token' git fetch origin",
        ]),
        &mut wrong,
    );
    expect_git_guard_refuses(
        &f.root,
        &rows(&[
            "git fetch origin main:main",
            "git fetch origin main:refs/heads/main",
            "git fetch origin +refs/heads/x:refs/heads/main",
            "git fetch origin main:refs/heads/master",
            "git fetch origin main:refs/heads/task/held-x",
        ]),
        &mut wrong,
    );
    report(&wrong);
}

/// TSK-1680 AC-5 (Grok review): a configured fetch mapping whose
/// destination lies outside the remote's own `refs/remotes/<name>/` makes a
/// plain fetch write a local branch, `main` included, as an explicit
/// destination on the line would, so git-guard refuses the fetch and the
/// pull. A negative mapping and a mapping with no destination write no ref
/// and still pass. Failed before the change: every refusal row passed.
#[test]
fn a_configured_mapping_outside_remote_tracking_refs_refuses() {
    if !isolated("a_configured_mapping_outside_remote_tracking_refs_refuses") {
        return;
    }
    let mut wrong = Vec::new();
    for mapping in [
        "+refs/heads/*:refs/heads/*",
        "+refs/heads/main:refs/heads/main",
        "refs/heads/x:refs/tags/x",
        "+refs/heads/*:refs/remotes/upstream/*",
        "+refs/heads/*:refs/remotes/origin-other/*",
    ] {
        let f = bare_origin(&format!("[remote \"origin\"]\n\tfetch = {mapping}\n"));
        let before = wrong.len();
        expect_git_guard_refuses(
            &f.root,
            &rows(&[
                "git fetch origin",
                "git fetch origin main",
                "git fetch",
                "git fetch --all",
                "git pull origin main",
            ]),
            &mut wrong,
        );
        for entry in &mut wrong[before..] {
            write!(entry, " [mapping {mapping}]").unwrap();
        }
    }
    for mapping in ["^refs/heads/secret", "refs/heads/main"] {
        let f = bare_origin(&format!("[remote \"origin\"]\n\tfetch = {mapping}\n"));
        let lines = rows(&["git fetch origin", "git fetch origin main"]);
        expect_pass(&f.root, &lines, &mut wrong);
        for row in &lines {
            let found = git_guard_verdict(&f.root, row);
            if !found.is_empty() {
                wrong.push(format!(
                    "git-guard should pass: {row}: {} [mapping {mapping}]",
                    shown(&found)
                ));
            }
        }
    }
    report(&wrong);
}

/// TSK-1680 AC-5 (Grok review): forms the review could not confirm from
/// exec-guard alone, pinned on the no-helper local bare fixture. git-guard
/// refuses `--refmap`, every explicit destination, a URL rewrite, a fetch
/// from a source that is not the configured remote, and a session write of
/// the remote's mapping, upload program or URL rewrite; exec-guard refuses
/// a line that sets Git configuration through the environment or names
/// another Git directory. This pins behaviour that already held before
/// TSK-1680.
#[test]
fn fetch_retargets_and_remote_config_writes_refuse_without_a_helper() {
    if !isolated("fetch_retargets_and_remote_config_writes_refuse_without_a_helper") {
        return;
    }
    let f = bare_origin("");
    let mut wrong = Vec::new();
    expect_refused(
        &f.root,
        &rows(&[
            "git fetch --refmap=+refs/heads/*:refs/heads/* origin main",
            "GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=core.fsmonitor GIT_CONFIG_VALUE_0=/bin/echo git fetch origin",
            "git --git-dir=/other/.git fetch origin",
        ]),
        &mut wrong,
    );
    expect_git_guard_refuses(
        &f.root,
        &rows(&[
            "git fetch --refmap=+refs/heads/*:refs/heads/* origin main",
            "git fetch origin main:refs/tags/v1",
            "git fetch origin main:refs/heads/feat/x",
            "GIT_SSH_COMMAND=/bin/echo git fetch ssh://example.invalid/r.git",
            "GIT_PROXY_COMMAND=/bin/echo git fetch git://example.invalid/r.git",
            "git config remote.origin.fetch +refs/heads/*:refs/heads/*",
            "git config --add remote.origin.fetch +refs/heads/main:refs/heads/main",
            "git config remote.origin.uploadpack /bin/echo",
            "git config url.file:///.insteadOf /",
        ]),
        &mut wrong,
    );
    let rewritten = bare_origin("[url \"file://\"]\n\tinsteadOf = /\n");
    expect_git_guard_refuses(
        &rewritten.root,
        &rows(&["git fetch origin", "git fetch origin main"]),
        &mut wrong,
    );
    report(&wrong);
}

/// Each row draws exec-guard's fetch-program refusal (TSK-1680).
fn expect_fetch_program(cwd: &Path, rows: &[String], wrong: &mut Vec<String>) {
    for row in rows {
        let found = verdict(cwd, row);
        if !found.iter().any(|finding| {
            finding.rule == "security.outward_actions"
                && finding.level == PolicyLevel::Block
                && finding.message.starts_with("fetch program:")
        }) {
            wrong.push(format!(
                "should refuse as a fetch program: {row}: {}",
                shown(&found)
            ));
        }
    }
}

/// Each row passes exec-guard and git-guard with no finding.
fn expect_both_pass(cwd: &Path, rows: &[String], wrong: &mut Vec<String>) {
    expect_pass(cwd, rows, wrong);
    for row in rows {
        let found = git_guard_verdict(cwd, row);
        if !found.is_empty() {
            wrong.push(format!("git-guard should pass: {row}: {}", shown(&found)));
        }
    }
}

/// TSK-1680 AC-5 (Grok review, Blocking and High 5): a fetch or pull the
/// TSK-1479 admission does not admit runs no program. A program carried in
/// an option, set with `-c`, configured (a credential helper that is not
/// the admitted one, `core.fsmonitor`, `remote.<name>.uploadpack`) or
/// assigned in the line's environment refuses, even when it is harmless as
/// a command of its own. The same program on another Git verb, or run
/// directly, is judged as before. Failed before the change: every refusal
/// row passed or drew only the account finding.
#[test]
fn a_fetch_program_refuses_without_the_admission() {
    if !isolated("a_fetch_program_refuses_without_the_admission") {
        return;
    }
    let mut wrong = Vec::new();
    let f = bare_origin("");
    expect_fetch_program(
        &f.root,
        &rows(&[
            "git fetch --upload-pack=/bin/echo origin",
            "git fetch --upload-pack /bin/echo origin",
            "git -c core.fsmonitor=/bin/echo fetch origin",
            "git -c core.sshCommand=/bin/echo fetch origin",
            "git pull --upload-pack=/bin/echo origin main",
            "GIT_SSH_COMMAND=/bin/echo git fetch origin",
            "GIT_SSH=/bin/echo git fetch origin",
            "GIT_ASKPASS=/bin/echo git fetch origin main",
        ]),
        &mut wrong,
    );
    expect_both_pass(
        &f.root,
        &rows(&[
            "/bin/echo",
            "git -c core.fsmonitor=/bin/echo status",
            "GIT_SSH_COMMAND=/bin/echo git log -1",
        ]),
        &mut wrong,
    );
    for (label, config) in [
        ("helper", "[credential]\n\thelper = !/bin/echo\n"),
        (
            "near-miss helper",
            "[credential]\n\thelper = !/usr/local/bin/gh2 auth git-credential\n",
        ),
        ("fsmonitor", "[core]\n\tfsmonitor = /bin/echo\n"),
        (
            "uploadpack",
            "[remote \"origin\"]\n\tuploadpack = /bin/echo\n",
        ),
    ] {
        let f = bare_origin(config);
        let before = wrong.len();
        expect_fetch_program(
            &f.root,
            &rows(&[
                "git fetch origin",
                "git fetch origin main",
                "git pull origin main",
            ]),
            &mut wrong,
        );
        for entry in &mut wrong[before..] {
            write!(entry, " [{label}]").unwrap();
        }
    }
    report(&wrong);
}

/// Each row is refused by git-guard, under any rule.
fn expect_git_guard_blocks(cwd: &Path, rows: &[String], wrong: &mut Vec<String>) {
    for row in rows {
        let found = git_guard_verdict(cwd, row);
        if !blocked(&found) {
            wrong.push(format!("git-guard should refuse: {row}: {}", shown(&found)));
        }
    }
}

/// TSK-1680 AC-5 (Grok review, High 1, 2 and 4 and Medium 2): a fetch or
/// pull writes only the configured mapping's remote-tracking refs, so
/// git-guard refuses `--tags`, `--prune-tags`, the `tag` keyword,
/// submodule recursion and the global `--shallow-file` in every spelling
/// Git accepts, and a `tagOpt`, `pruneTags` or recursion setting that turns
/// them on. Pruning, turning recursion off and `tagOpt = --no-tags` still
/// pass. Failed before the change: every refusal row passed git-guard
/// except `--shallow-file=<path>`, which a configuration read failure
/// refused by accident; `--shallow-file <path>` passed.
#[test]
fn fetch_tag_and_submodule_forms_refuse() {
    if !isolated("fetch_tag_and_submodule_forms_refuse") {
        return;
    }
    let mut wrong = Vec::new();
    let f = bare_origin("");
    expect_git_guard_refuses(
        &f.root,
        &rows(&[
            "git fetch --tags origin",
            "git fetch -t origin",
            "git fetch --ta origin",
            "git fetch --prune-tags origin",
            "git fetch -P origin",
            "git fetch -pt origin",
            "git fetch -qP origin",
            "git fetch origin tag v1",
            "git fetch origin main tag v1",
            "git fetch --recurse-submodules origin",
            "git fetch --recurse-submodules=yes origin",
            "git fetch --recurse-submodules=on-demand origin",
            "git fetch --rec origin",
            "git pull --tags origin main",
            "git pull --recurse-submodules origin main",
        ]),
        &mut wrong,
    );
    expect_git_guard_blocks(
        &f.root,
        &rows(&[
            "git --shallow-file=/tmp/outside fetch origin",
            "git --shallow-file /tmp/outside fetch origin",
        ]),
        &mut wrong,
    );
    expect_both_pass(
        &f.root,
        &rows(&[
            "git fetch -p origin",
            "git fetch --prune origin",
            "git fetch --no-recurse-submodules origin",
            "git fetch --recurse-submodules=no origin",
            "git fetch -q origin main",
            "git fetch --no-tags origin main",
        ]),
        &mut wrong,
    );
    for (label, config, refused) in [
        (
            "tagOpt tags",
            "[remote \"origin\"]\n\ttagOpt = --tags\n",
            true,
        ),
        ("fetch.pruneTags", "[fetch]\n\tpruneTags = true\n", true),
        (
            "remote pruneTags",
            "[remote \"origin\"]\n\tpruneTags = true\n",
            true,
        ),
        (
            "recurse true",
            "[fetch]\n\trecurseSubmodules = true\n",
            true,
        ),
        (
            "recurse on-demand",
            "[fetch]\n\trecurseSubmodules = on-demand\n",
            true,
        ),
        ("submodule.recurse", "[submodule]\n\trecurse = true\n", true),
        (
            "tagOpt no-tags",
            "[remote \"origin\"]\n\ttagOpt = --no-tags\n",
            false,
        ),
        ("pruneTags off", "[fetch]\n\tpruneTags = false\n", false),
        ("recurse off", "[submodule]\n\trecurse = false\n", false),
    ] {
        let f = bare_origin(config);
        let before = wrong.len();
        let lines = rows(&["git fetch origin", "git fetch -p origin"]);
        if refused {
            expect_git_guard_refuses(&f.root, &lines, &mut wrong);
        } else {
            expect_both_pass(&f.root, &lines, &mut wrong);
        }
        for entry in &mut wrong[before..] {
            write!(entry, " [{label}]").unwrap();
        }
    }
    report(&wrong);
}

/// TSK-1752: read-only `flock --version` and `flock --help` with no
/// positional inner command pass both guards, while every `flock` form that
/// takes a lock file, `-c`/`--command`, extra args, abbreviations, or an
/// inner command stays fail-closed under `git.agent_push_refused_branches`.
#[test]
fn flock_readonly_version_and_help_allowed_while_inner_commands_stay_blocked() {
    let landed = LANDED_POLICY.replacen(r#"{"git":{"#, r#"{"git":{"hook_integrity":"off","#, 1);
    let f = Fixture::landed(&landed, "", |_, _| {});
    let strict = crate::hooks::sandbox_state::Outcome::Strict("default strict test trigger".into());
    let mut wrong = Vec::new();

    for cmd in [
        "flock --version",
        "flock --help",
        "/usr/bin/flock --version",
        "/usr/bin/flock --help",
        "command flock --version",
        "flock --version 2>&1",
        "flock --version && echo ok",
    ] {
        let git = git_guard_verdict(&f.root, cmd);
        if blocked(&git) {
            wrong.push(format!("git-guard should pass: {cmd}: {}", shown(&git)));
        }
        let exec = evaluate_at(
            cmd,
            &SecuritySection::default(),
            PolicyLevel::Block,
            &f.root,
            &f.root,
        );
        if blocked(&exec) {
            wrong.push(format!("exec-guard should pass: {cmd}: {}", shown(&exec)));
        }
        let exec_strict = crate::hooks::exec_guard::evaluate_ruled(
            cmd,
            true,
            &SecuritySection::default(),
            PolicyLevel::Block,
            &f.root,
            &f.root,
            &strict,
        );
        if blocked(&exec_strict) {
            wrong.push(format!(
                "exec-guard (strict) should pass: {cmd}: {}",
                shown(&exec_strict)
            ));
        }
    }

    for cmd in [
        "flock",
        "flock /tmp/lock",
        "flock /tmp/lock echo hi",
        "flock /tmp/lock git status",
        "flock /tmp/lock git push origin HEAD:refs/heads/integration/EPC-001-line",
        "flock -c 'git push origin HEAD:refs/heads/integration/EPC-001-line' /tmp/lock",
        "flock --version echo hi",
        "flock --version git push origin main",
        "flock --help /tmp/lock git push origin main",
        "flock --version -c 'git push origin main' /tmp/lock",
        "flock /tmp/lock --version",
        "flock -- --version",
        "flock --vers",
        "flock -V",
        "flock -h",
        "xargs flock <<< '--version'",
        "flock --version; git push origin main",
    ] {
        let git = git_guard_verdict(&f.root, cmd);
        if !agent_push_refused(&git) {
            wrong.push(format!(
                "git-guard should refuse under {AGENT_PUSH}: {cmd}: {}",
                shown(&git)
            ));
        }
        let exec = evaluate_at(
            cmd,
            &SecuritySection::default(),
            PolicyLevel::Off,
            &f.root,
            &f.root,
        );
        if !agent_push_refused(&exec) {
            wrong.push(format!(
                "exec-guard should refuse under {AGENT_PUSH}: {cmd}: {}",
                shown(&exec)
            ));
        }
    }
    report(&wrong);
}

/// The system `osxkeychain` helper, as Homebrew's Git ships it.
const SYSTEM_KEYCHAIN: &str = "[credential]\n\thelper = osxkeychain\n";
/// The global configuration `gh auth setup-git` writes for `origin`'s host:
/// an empty value that clears `osxkeychain`, then the GitHub CLI helper.
const GLOBAL_GH_SETUP: &str =
    "[credential \"https://localhost\"]\n\thelper =\n\thelper = !/opt/homebrew/bin/gh auth git-credential\n";

/// 28 December 2026, case 4: an admitted push or fetch whose output goes
/// through text filters (`2>&1 | grep -v ... | tail -15`) was refused under
/// the account rule, with the helper configured globally as `gh auth
/// setup-git` writes it. The bare push passed with the same configuration:
/// the closed form refused the redirection and the pipe. A filter that can
/// run a program or write a file, a second command, a file redirection, and
/// every refused name, remote and address still keep the refusal.
#[test]
fn admitted_transport_output_through_text_filters_passes() {
    if !isolated_with_global(
        "admitted_transport_output_through_text_filters_passes",
        Some(SYSTEM_KEYCHAIN),
        Some(GLOBAL_GH_SETUP),
    ) {
        return;
    }
    let f = Fixture::new("");
    let mut wrong = Vec::new();
    // The configuration alone is admitted.
    expect_pass(
        &f.root,
        &rows(&["git push origin task/agent-work", "git fetch origin"]),
        &mut wrong,
    );
    expect_pass(
        &f.root,
        &rows(&[
            "git push origin task/agent-work 2>&1 | grep -v '^remote:' | tail -15",
            "git push origin HEAD:refs/heads/fix/agent-other 2>&1 | tail -15",
            "git push -u origin HEAD 2>&1 | grep -v \"Enumerating objects\" | tail -n 15",
            "git push origin task/agent-work | head -5",
            "git fetch origin 2>&1 | tail -3",
            "git fetch -q --prune origin main 2>&1 | wc -l",
        ]),
        &mut wrong,
    );
    expect_account(
        &f.root,
        &rows(&[
            // A stage that runs a program or writes a file.
            "git push origin task/agent-work 2>&1 | sh",
            "git push origin task/agent-work 2>&1 | sed -n 1p",
            "git push origin task/agent-work 2>&1 | tee push.log",
            "git push origin task/agent-work 2>&1 | xargs echo",
            "git push origin task/agent-work > push.log 2>&1",
            "git push origin task/agent-work 2>&1 | tail -15 > push.log",
            // A second command, a background job or an expansion.
            "git push origin task/agent-work 2>&1 | tail -15 && git fetch origin",
            "git push origin task/agent-work 2>&1 | tail -15; git fetch origin",
            "git push origin task/agent-work 2>&1 | tail -15 &",
            "git push origin task/agent-work 2>&1 | tail $(echo -15)",
            "git push origin task/agent-work 2>&1 | grep -v 'a' 'b' | git fetch origin",
            // Ambiguous or unmodelled grep forms withhold the admission.
            "git push origin task/agent-work 2>&1 | grep .env -e '^remote:'",
            "git push origin task/agent-work 2>&1 | grep --color .env",
            "git push origin task/agent-work 2>&1 | grep '^remote:' -v",
            // A filter in front of the push.
            "echo x | git push origin task/agent-work",
            // Another remote or address.
            "git push https://elsewhere.example.invalid/x.git HEAD:refs/heads/task/agent-work 2>&1 | tail -15",
            "git push upstream HEAD:refs/heads/task/agent-work 2>&1 | tail -15",
            "git push --force origin task/agent-work 2>&1 | tail -15",
        ]),
        &mut wrong,
    );
    expect_both_refuse(
        &f.root,
        &rows(&[
            "git push origin main 2>&1 | tail -15",
            "git push origin HEAD:refs/heads/integration/EPC-001-line 2>&1 | grep -v x | tail -15",
        ]),
        &mut wrong,
    );
    // Repair round: a file operand of a filter after the pipe is still
    // judged as a read; the filter reads that file, not only the output.
    for row in [
        "git push origin task/agent-work 2>&1 | tail -3 id_rsa",
        "git push origin task/agent-work 2>&1 | grep x ~/.ssh/id_rsa",
        "git push origin task/agent-work 2>&1 | wc -l .netrc",
        "git fetch origin 2>&1 | head -5 ~/.aws/credentials",
        "git push origin task/agent-work 2>&1 | grep -v '^remote:' | tail -15 .env",
        "git push origin task/agent-work 2>&1 | grep -v '^remote:' .env",
        "git push origin task/agent-work 2>&1 | grep .env -e '^remote:'",
        "git push origin task/agent-work 2>&1 | grep -f .env '^remote:'",
        "git push origin task/agent-work 2>&1 | grep -e '^remote:' .env",
        "git push origin task/agent-work 2>&1 | head -5 .env",
        "git push origin task/agent-work 2>&1 | wc -l .env",
        "git push origin task/agent-work 2>&1 | wc --files0-from=.env",
        "git push origin task/agent-work 2>&1 | tail -15 -- .env",
    ] {
        let found = verdict(&f.root, row);
        if !found
            .iter()
            .any(|v| v.rule == "security.secret_reads" && v.level == PolicyLevel::Block)
        {
            wrong.push(format!(
                "should refuse under security.secret_reads: {row}: {}",
                shown(&found)
            ));
        }
    }
    report(&wrong);
}

/// Case 4's filtered forms with another helper Git also runs: the system
/// `osxkeychain` with no reset after it keeps the account rule.
#[test]
fn filtered_transport_with_another_helper_keeps_the_account_rule() {
    if !isolated_with(
        "filtered_transport_with_another_helper_keeps_the_account_rule",
        Some(SYSTEM_KEYCHAIN),
    ) {
        return;
    }
    let mut wrong = Vec::new();
    expect_account(
        &Fixture::new(PLAIN_HELPER).root,
        &rows(&[
            "git push origin task/agent-work 2>&1 | tail -15",
            "git fetch origin 2>&1 | tail -3",
        ]),
        &mut wrong,
    );
    report(&wrong);
}

/// 28 December 2026, case 5: `git archive` into a local file contacts no
/// remote, so no credential helper runs; with the GitHub CLI helper
/// configured it was refused under the account rule. `--remote` in any
/// spelling still starts the helper, an archive of a repository at the
/// host through `gh` stays refused, and an archive written onto a hook
/// stays refused.
#[test]
fn a_local_archive_runs_no_credential_helper() {
    if !isolated("a_local_archive_runs_no_credential_helper") {
        return;
    }
    let mut wrong = Vec::new();
    for helper in [GH_HELPER, PLAIN_HELPER] {
        let f = Fixture::new(helper);
        let local = rows(&[
            "git archive --format=tar.gz -o ../out.tar.gz HEAD",
            "git archive -o out.zip HEAD",
            "git archive --format=tar HEAD > out.tar",
            "git archive --prefix=p/ -o out.tar HEAD README.md",
        ]);
        expect_pass(&f.root, &local, &mut wrong);
        for row in &local {
            let found = git_guard_verdict(&f.root, row);
            if !found.is_empty() {
                wrong.push(format!("git-guard should pass: {row}: {}", shown(&found)));
            }
        }
        expect_account(
            &f.root,
            &rows(&[
                "git archive --remote=origin HEAD > x.tar",
                "git archive --remote origin -o x.tar HEAD",
                "git archive --rem=origin HEAD > x.tar",
                "git archive -o x.tar --remote=https://localhost/example/project.git HEAD",
                "git archive \"$OPT\" HEAD > x.tar",
            ]),
            &mut wrong,
        );
        expect_refused(
            &f.root,
            &rows(&[
                "gh repo archive o/r --yes",
                "git archive -o .git/hooks/pre-commit HEAD",
            ]),
            &mut wrong,
        );
    }
    report(&wrong);
}
