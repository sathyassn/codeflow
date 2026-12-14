//! TSK-1077: the default branch, resolved to one commit, is the only local
//! policy authority. No line supplies a policy, an exception or a level,
//! and no state is guessed: an unset remote `HEAD`, an empty tracking
//! namespace and an unreadable authority refuse with their remedy.
use codeflow_core::hooks::landed_policy;
use codeflow_core::hooks::path_policy::{self, PathPolicy};
use git2::{Oid, Repository};

const RECORD: &str = "project-management/tasks/TSK-007.md";

/// A remote git cannot reach and that opens no socket and looks up no host,
/// so a test that asks it never leaves the machine (TSK-1156).
const UNREACHABLE_REMOTE: &str = "file:///nonexistent/codeflow-origin.git";

struct Fixture {
    dir: tempfile::TempDir,
    repo: Repository,
}

impl Fixture {
    /// A repository on `task/TSK-007-authority` with the remote `origin`
    /// at `url` and no tracking refs yet.
    fn new(url: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(dir.path()).unwrap();
        repo.set_head("refs/heads/task/TSK-007-authority").unwrap();
        repo.remote("origin", url).unwrap();
        Self { dir, repo }
    }

    fn root(&self) -> &std::path::Path {
        self.dir.path()
    }

    fn put(&self, path: &str, mode: u32, contents: &[u8]) {
        let mut index = self.repo.index().unwrap();
        index
            .add(&git2::IndexEntry {
                ctime: git2::IndexTime::new(0, 0),
                mtime: git2::IndexTime::new(0, 0),
                dev: 0,
                ino: 0,
                mode,
                uid: 0,
                gid: 0,
                file_size: u32::try_from(contents.len()).unwrap(),
                id: self.repo.blob(contents).unwrap(),
                flags: 0,
                flags_extended: 0,
                path: path.as_bytes().to_vec(),
            })
            .unwrap();
        index.write().unwrap();
    }

    fn drop_path(&self, path: &str) {
        let mut index = self.repo.index().unwrap();
        index.remove_path(std::path::Path::new(path)).unwrap();
        index.write().unwrap();
    }

    /// Commit the index with `files` written into it first.
    fn commit(&self, files: &[(&str, &str)], parents: &[Oid]) -> Oid {
        for (path, text) in files {
            self.put(path, 0o100_644, text.as_bytes());
        }
        let tree = self
            .repo
            .find_tree(self.repo.index().unwrap().write_tree().unwrap())
            .unwrap();
        let sig = git2::Signature::now("Tester", "test@example.invalid").unwrap();
        let parents: Vec<_> = parents
            .iter()
            .map(|p| self.repo.find_commit(*p).unwrap())
            .collect();
        self.repo
            .commit(
                None,
                &sig,
                &sig,
                "chore: authority fixture",
                &tree,
                &parents.iter().collect::<Vec<_>>(),
            )
            .unwrap()
    }

    fn tracking(&self, name: &str, id: Oid) {
        self.repo
            .reference(&format!("refs/remotes/origin/{name}"), id, true, "fixture")
            .unwrap();
    }

    fn remote_head(&self, target: &str) {
        self.repo
            .reference_symbolic("refs/remotes/origin/HEAD", target, true, "fixture")
            .unwrap();
    }

    /// The task branch at `id`, with `id`'s files in the working copy's
    /// policy file too when it holds one.
    fn on_branch(&self, id: Oid) {
        self.repo
            .reference("refs/heads/task/TSK-007-authority", id, true, "fixture")
            .unwrap();
    }
}

fn record(target: &str) -> String {
    format!("---\nid: TSK-007\nintegration_target: \"{target}\"\n---\n")
}

const MAIN_POLICY: &str = r#"{"git":{"force_push_unprotected":"allow"}}"#;
const LINE_POLICY: &str = r#"{"git":{"force_push_unprotected":"block","blocked_names":[{"pattern":"*.pem","except_under":["fixtures"],"reason":"line exception"}]}}"#;

/// `main` with a plain policy and `integration/line` whose policy adds a
/// `*.pem` exception under `fixtures/` and a stricter level, with the task
/// record on the line declaring it, and remote `HEAD` set to `main`.
fn line_fixture() -> (Fixture, Oid, Oid) {
    let f = Fixture::new(UNREACHABLE_REMOTE);
    let main = f.commit(&[(".codeflow/policy.json", MAIN_POLICY)], &[]);
    let line = f.commit(
        &[
            (".codeflow/policy.json", LINE_POLICY),
            (RECORD, &record("integration/line")),
        ],
        &[main],
    );
    f.tracking("main", main);
    f.tracking("integration/line", line);
    f.remote_head("refs/remotes/origin/main");
    f.on_branch(line);
    (f, main, line)
}

/// AC-1: the line's exception and its stricter level are ignored; the
/// default branch alone decides. Before TSK-1077 both applied.
#[test]
fn a_line_exception_and_stricter_level_are_ignored() {
    let (f, main, _) = line_fixture();
    let authority = landed_policy::load(f.root()).unwrap();
    assert_eq!(
        authority.source, "refs/remotes/origin/main",
        "{}",
        authority.source
    );
    assert_eq!(
        authority.policy.git.force_push_unprotected,
        codeflow_core::hooks::PolicyLevel::Allow,
        "the line's stricter level is not the authority's"
    );
    let paths = PathPolicy::from_git(&authority.policy.git).unwrap();
    f.put("fixtures/cert.pem", 0o100_644, b"public");
    let report = path_policy::staged(&f.repo, &paths).unwrap();
    assert!(
        !report.violations.is_empty(),
        "the line's exception does not admit fixtures/cert.pem: {report:?}"
    );
    let diagnostic = landed_policy::diagnostic(f.root()).unwrap();
    assert!(
        diagnostic.contains(&format!("refs/remotes/origin/main at {main}")),
        "{diagnostic}"
    );
}

/// The live case of 2026-10-30: `main` and a line hold the task's record
/// with different targets (a retarget made on the line only). Before
/// TSK-1077 every guarded command refused because the records disagreed;
/// records are no longer read, so the default branch judges.
#[test]
fn records_that_disagree_on_the_target_no_longer_refuse() {
    let f = Fixture::new(UNREACHABLE_REMOTE);
    let main = f.commit(
        &[
            (".codeflow/policy.json", MAIN_POLICY),
            (RECORD, &record("integration/EPC-022-old")),
        ],
        &[],
    );
    let line = f.commit(
        &[
            (".codeflow/policy.json", LINE_POLICY),
            (RECORD, &record("integration/EPC-024-new")),
        ],
        &[main],
    );
    f.tracking("main", main);
    f.tracking("integration/EPC-022-old", main);
    f.tracking("integration/EPC-024-new", line);
    f.remote_head("refs/remotes/origin/main");
    f.on_branch(line);
    let authority = landed_policy::load(f.root()).unwrap();
    assert_eq!(authority.source, "refs/remotes/origin/main");
    assert_eq!(
        authority.policy.git.force_push_unprotected,
        codeflow_core::hooks::PolicyLevel::Allow
    );
}

/// `git.root_branch` keeps its root-checkout role and is no policy source.
#[test]
fn the_root_branch_is_no_policy_source() {
    let f = Fixture::new(UNREACHABLE_REMOTE);
    let main = f.commit(
        &[(
            ".codeflow/policy.json",
            r#"{"git":{"root_branch":"integration/root","force_push_unprotected":"allow"}}"#,
        )],
        &[],
    );
    let line = f.commit(&[(".codeflow/policy.json", LINE_POLICY)], &[main]);
    f.tracking("main", main);
    f.tracking("integration/root", line);
    f.remote_head("refs/remotes/origin/main");
    f.on_branch(main);
    let authority = landed_policy::load(f.root()).unwrap();
    assert_eq!(authority.source, "refs/remotes/origin/main");
    assert_eq!(
        authority.policy.git.force_push_unprotected,
        codeflow_core::hooks::PolicyLevel::Allow
    );
}

/// AC-2: with remote `HEAD` unset, a sole `origin/main` or `origin/master`
/// is not taken as the default branch; the refusal names
/// `git remote set-head origin -a`.
#[test]
fn an_unset_remote_head_refuses_instead_of_guessing() {
    for name in ["main", "master"] {
        let f = Fixture::new(UNREACHABLE_REMOTE);
        let tip = f.commit(&[(".codeflow/policy.json", MAIN_POLICY)], &[]);
        f.tracking(name, tip);
        f.on_branch(tip);
        let error = landed_policy::load(f.root())
            .err()
            .unwrap_or_else(|| panic!("a sole origin/{name} is not an authority"));
        assert!(error.contains("git remote set-head origin -a"), "{error}");
    }
}

/// AC-2: only a fully qualified branch of the remote is an authority:
/// remote `HEAD` naming a tag, a local branch, a short name or a ref that
/// is not symbolic refuses.
/// A case that points remote `HEAD` somewhere other than a tracking branch.
type Spoil = fn(&Fixture, Oid);

#[test]
fn only_a_tracking_branch_is_an_authority() {
    let cases: [(&str, Spoil); 4] = [
        ("a tag", |f, tip| {
            f.repo
                .reference("refs/tags/v1", tip, true, "fixture")
                .unwrap();
            f.remote_head("refs/tags/v1");
        }),
        ("a local branch", |f, tip| {
            f.repo
                .reference("refs/heads/develop", tip, true, "fixture")
                .unwrap();
            f.remote_head("refs/heads/develop");
        }),
        ("a short name", |f, _| {
            std::fs::write(
                f.repo.path().join("refs/remotes/origin/HEAD"),
                "ref: main\n",
            )
            .unwrap();
        }),
        ("a direct ref", |f, tip| {
            f.repo
                .reference("refs/remotes/origin/HEAD", tip, true, "fixture")
                .unwrap();
        }),
    ];
    for (what, set) in cases {
        let f = Fixture::new(UNREACHABLE_REMOTE);
        let tip = f.commit(&[(".codeflow/policy.json", MAIN_POLICY)], &[]);
        f.tracking("main", tip);
        f.on_branch(tip);
        set(&f, tip);
        let error = landed_policy::load(f.root())
            .err()
            .unwrap_or_else(|| panic!("remote HEAD naming {what} is not an authority"));
        assert!(
            error.contains("git remote set-head origin -a"),
            "{what}: {error}"
        );
    }
}

/// A repository at `path` holding one commit, or none when `empty`.
fn upstream(path: &std::path::Path, empty: bool) {
    let repo = Repository::init_bare(path).unwrap();
    if !empty {
        let tree = repo
            .find_tree(repo.treebuilder(None).unwrap().write().unwrap())
            .unwrap();
        let sig = git2::Signature::now("Tester", "test@example.invalid").unwrap();
        repo.commit(
            Some("refs/heads/main"),
            &sig,
            &sig,
            "chore: seed",
            &tree,
            &[],
        )
        .unwrap();
    }
}

/// AC-3: a remote that has refs while the local tracking namespace is
/// empty refuses with the fetch route; before TSK-1077 `HEAD` judged.
#[test]
fn an_empty_namespace_for_a_remote_with_refs_refuses_with_the_fetch_route() {
    let remote = tempfile::tempdir().unwrap();
    upstream(remote.path(), false);
    let f = Fixture::new(remote.path().to_str().unwrap());
    let tip = f.commit(&[(".codeflow/policy.json", MAIN_POLICY)], &[]);
    f.on_branch(tip);
    let error = landed_policy::load(f.root())
        .err()
        .expect("an empty namespace for a remote with refs refuses");
    assert!(error.contains("git fetch origin"), "{error}");
}

/// AC-3: a remote that advertises no refs is labelled initialization, and
/// no remote at all is labelled local only.
#[test]
fn initialization_and_local_only_are_labelled() {
    let remote = tempfile::tempdir().unwrap();
    upstream(remote.path(), true);
    let f = Fixture::new(remote.path().to_str().unwrap());
    let tip = f.commit(&[(".codeflow/policy.json", MAIN_POLICY)], &[]);
    f.on_branch(tip);
    let authority = landed_policy::load(f.root()).unwrap();
    assert!(
        authority.source.contains("initialization"),
        "{}",
        authority.source
    );
    f.repo.remote_delete("origin").unwrap();
    let authority = landed_policy::load(f.root()).unwrap();
    assert!(
        authority.source.contains("local only"),
        "{}",
        authority.source
    );
}

/// AC-3: a remote that cannot be asked refuses, never guessing that it is
/// empty.
#[test]
fn an_unreachable_remote_with_an_empty_namespace_refuses() {
    let missing = tempfile::tempdir().unwrap();
    let f = Fixture::new(missing.path().join("absent.git").to_str().unwrap());
    let tip = f.commit(&[(".codeflow/policy.json", MAIN_POLICY)], &[]);
    f.on_branch(tip);
    let error = landed_policy::load(f.root())
        .err()
        .expect("an unreachable remote is not an empty one");
    assert!(error.contains("git fetch origin"), "{error}");
}

/// The question to the remote runs no command the repository configures:
/// neither an `ext::` URL the configuration allows nor a configured upload
/// command. The guards ask it on every command while the namespace is
/// empty, so it must not be a way to run code.
#[cfg(unix)]
#[test]
fn asking_the_remote_runs_no_configured_command() {
    let remote = tempfile::tempdir().unwrap();
    upstream(remote.path(), true);
    let marker = tempfile::tempdir().unwrap();
    let ran = marker.path().join("ran");
    let shown = ran.to_str().unwrap();
    // A URL that runs a command, which the configuration allows.
    let f = Fixture::new(&format!("ext::sh -c touch% {shown}"));
    let mut config = f.repo.config().unwrap();
    config.set_str("protocol.ext.allow", "always").unwrap();
    let tip = f.commit(&[(".codeflow/policy.json", MAIN_POLICY)], &[]);
    f.on_branch(tip);
    let error = landed_policy::load(f.root())
        .err()
        .expect("a transport that runs a command is not asked");
    assert!(error.contains("git fetch origin"), "{error}");
    assert!(!ran.exists(), "the ext:: command ran");
    // A configured upload command on a reachable empty repository.
    f.repo.remote_delete("origin").unwrap();
    f.repo
        .remote("origin", remote.path().to_str().unwrap())
        .unwrap();
    config
        .set_str(
            "remote.origin.uploadpack",
            &format!("sh -c 'touch {shown}; exec git-upload-pack \"$@\"' upload"),
        )
        .unwrap();
    let authority = landed_policy::load(f.root()).unwrap();
    assert!(
        authority.source.contains("initialization"),
        "{}",
        authority.source
    );
    assert!(!ran.exists(), "the configured upload command ran");
}

/// Each repository setting that git would run as a command on the way to
/// a remote: none runs when the authority asks the remote, and none can
/// make a remote with refs read as empty (each case refuses with the fetch
/// route). Review round 01 F1.
#[cfg(unix)]
#[test]
fn no_configured_transport_command_runs_or_fabricates_initialization() {
    let marker = tempfile::tempdir().unwrap();
    let ran = marker.path().join("ran");
    let touch = format!("sh -c 'touch {}' --", ran.display());
    let touch = touch.as_str();
    let cases: [(&str, &[(&str, &str)]); 5] = [
        // An SSH command, for an SSH remote.
        ("ssh://127.0.0.1:9/repo.git", &[("core.sshCommand", touch)]),
        // A proxy command, for a git:// remote.
        ("git://127.0.0.1:9/repo.git", &[("core.gitProxy", touch)]),
        // A remote helper by a `vcs` name the configuration allows.
        (
            "https://127.0.0.1:9/repo.git",
            &[
                ("remote.origin.vcs", "touchy"),
                ("protocol.touchy.allow", "always"),
            ],
        ),
        // A URL rewritten to a command transport.
        (
            "fixture",
            &[
                ("url.ext::sh -c touch% /tmp/never.insteadOf", "fixture"),
                ("protocol.ext.allow", "always"),
            ],
        ),
        // A credential helper and an askpass program.
        (
            "http://127.0.0.1:9/repo.git",
            &[("credential.helper", touch), ("core.askPass", touch)],
        ),
    ];
    for (url, settings) in cases {
        let f = Fixture::new(url);
        let mut config = f.repo.config().unwrap();
        for (key, value) in settings {
            config.set_str(key, value).unwrap();
        }
        let tip = f.commit(&[(".codeflow/policy.json", MAIN_POLICY)], &[]);
        f.on_branch(tip);
        let error = landed_policy::load(f.root())
            .err()
            .unwrap_or_else(|| panic!("{url}: an unasked remote is no initialization"));
        assert!(error.contains("git fetch origin"), "{url}: {error}");
        assert!(!ran.exists(), "{url}: a configured command ran");
    }
}

#[cfg(unix)]
fn run_inherited_transport_env_child(mode: &str) {
    let assert_refused_without_running = |url: &str, set_ssh_config: bool| {
        let ran = std::path::PathBuf::from(
            std::env::var_os("CODEFLOW_POLICY_AUTHORITY_ENV_MARKER").unwrap(),
        );
        let f = Fixture::new(url);
        if set_ssh_config {
            let touch = format!("sh -c 'touch {}' --", ran.display());
            f.repo
                .config()
                .unwrap()
                .set_str("core.sshCommand", &touch)
                .unwrap();
        }
        let tip = f.commit(&[(".codeflow/policy.json", MAIN_POLICY)], &[]);
        f.on_branch(tip);
        let error = landed_policy::load(f.root()).err().unwrap_or_else(|| {
            panic!("{url}: inherited transport env must not fabricate initialization")
        });
        assert!(error.contains("git fetch origin"), "{url}: {error}");
        assert!(!ran.exists(), "{url}: an inherited transport command ran");
    };

    match mode {
        "ssh_command_only" | "ssh_only" => {
            assert_refused_without_running("ssh://127.0.0.1:9/repo.git", false);
        }
        "proxy_command_only" => {
            assert_refused_without_running("git://127.0.0.1:9/repo.git", false);
        }
        "marker" => {
            for url in ["ssh://127.0.0.1:9/repo.git", "git://127.0.0.1:9/repo.git"] {
                assert_refused_without_running(url, true);
            }
        }
        "sandbox" => {
            no_configured_transport_command_runs_or_fabricates_initialization();
            let remote = tempfile::tempdir().unwrap();
            upstream(remote.path(), true);
            let f = Fixture::new(remote.path().to_str().unwrap());
            let tip = f.commit(&[(".codeflow/policy.json", MAIN_POLICY)], &[]);
            f.on_branch(tip);
            let authority = landed_policy::load(f.root()).unwrap();
            assert!(
                authority.source.contains("initialization"),
                "{}",
                authority.source
            );
        }
        other => panic!("unexpected child mode: {other}"),
    }
}

/// Inherited transport environment variables (`GIT_SSH_COMMAND`, `GIT_SSH`,
/// `GIT_PROXY_COMMAND`) from an agent seat sandbox neither run nor fabricate
/// initialization when the policy authority asks an empty-namespace remote,
/// both individually (unshadowed) and combined, and never break local
/// initialization.
#[cfg(unix)]
#[test]
fn inherited_transport_env_vars_neither_run_nor_fabricate_initialization() {
    use std::os::unix::fs::PermissionsExt as _;

    if let Ok(mode) = std::env::var("CODEFLOW_POLICY_AUTHORITY_ENV_CHILD") {
        run_inherited_transport_env_child(&mode);
        return;
    }

    let marker = tempfile::tempdir().unwrap();
    let exe = std::env::current_exe().unwrap();
    let args = [
        "--exact",
        "inherited_transport_env_vars_neither_run_nor_fabricate_initialization",
        "--nocapture",
    ];

    let run_marker_case = |mode: &str, set: &[(&str, &std::ffi::OsStr)], remove: &[&str]| {
        let ran = marker.path().join(format!("ran-{mode}"));
        let mut cmd = std::process::Command::new(&exe);
        cmd.args(args)
            .env("CODEFLOW_POLICY_AUTHORITY_ENV_CHILD", mode)
            .env("CODEFLOW_POLICY_AUTHORITY_ENV_MARKER", &ran);
        for (key, value) in set {
            cmd.env(key, value);
        }
        for key in remove {
            cmd.env_remove(key);
        }
        let out = cmd.output().unwrap();
        assert!(
            out.status.success(),
            "{mode} child failed:\n{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(!ran.exists(), "{mode}: an inherited transport command ran");
    };

    let make_commands = |mode: &str| {
        let ran = marker.path().join(format!("ran-{mode}"));
        let touch = std::ffi::OsString::from(format!("sh -c 'touch {}' --", ran.display()));
        let ssh_script = marker.path().join(format!("fake-ssh-{mode}"));
        std::fs::write(&ssh_script, format!("#!/bin/sh\ntouch {}\n", ran.display())).unwrap();
        std::fs::set_permissions(&ssh_script, std::fs::Permissions::from_mode(0o755)).unwrap();
        (touch, ssh_script.into_os_string())
    };

    // Each transport variable unshadowed on its own.
    let (touch, _) = make_commands("ssh_command_only");
    run_marker_case(
        "ssh_command_only",
        &[("GIT_SSH_COMMAND", touch.as_os_str())],
        &["GIT_SSH", "GIT_PROXY_COMMAND"],
    );

    let (_, ssh_script) = make_commands("ssh_only");
    run_marker_case(
        "ssh_only",
        &[("GIT_SSH", ssh_script.as_os_str())],
        &["GIT_SSH_COMMAND", "GIT_PROXY_COMMAND"],
    );

    let (touch, _) = make_commands("proxy_command_only");
    run_marker_case(
        "proxy_command_only",
        &[("GIT_PROXY_COMMAND", touch.as_os_str())],
        &["GIT_SSH_COMMAND", "GIT_SSH"],
    );

    // Combined transport environment variables alongside configured core.sshCommand.
    let (touch, ssh_script) = make_commands("marker");
    run_marker_case(
        "marker",
        &[
            ("GIT_SSH_COMMAND", touch.as_os_str()),
            ("GIT_SSH", ssh_script.as_os_str()),
            ("GIT_PROXY_COMMAND", touch.as_os_str()),
        ],
        &[],
    );

    for ssh_cmd in ["/bin/false", "/bin/true"] {
        for (label, set_ssh_command) in [("combined", true), ("ssh_only", false)] {
            let mut cmd = std::process::Command::new(&exe);
            cmd.args(args)
                .env("CODEFLOW_POLICY_AUTHORITY_ENV_CHILD", "sandbox")
                .env("GIT_SSH", ssh_cmd);
            if set_ssh_command {
                cmd.env("GIT_SSH_COMMAND", ssh_cmd);
            } else {
                cmd.env_remove("GIT_SSH_COMMAND");
            }
            let out = cmd.output().unwrap();
            assert!(
                out.status.success(),
                "sandbox child ({label}, {ssh_cmd}) failed:\n{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
}

/// AC-5: read, parse and object errors at the authority refuse; a proven
/// absence of the policy file selects the shipped defaults even when the
/// working copy is weakened.
#[test]
fn authority_errors_refuse_and_a_proven_absence_selects_the_defaults() {
    let f = Fixture::new(UNREACHABLE_REMOTE);
    let absent = f.commit(&[("README.md", "readme\n")], &[]);
    f.tracking("main", absent);
    f.remote_head("refs/remotes/origin/main");
    f.on_branch(absent);
    std::fs::create_dir_all(f.root().join(".codeflow")).unwrap();
    std::fs::write(
        f.root().join(".codeflow/policy.json"),
        r#"{"git":{"path_policy":"off","secret_scan":"off"}}"#,
    )
    .unwrap();
    let authority = landed_policy::load(f.root()).unwrap();
    assert_eq!(
        serde_json::to_value(&authority.policy).unwrap(),
        serde_json::to_value(codeflow_core::hooks::Policy::default()).unwrap(),
        "a proven absence selects the shipped defaults"
    );
    assert!(authority.local_differs);

    // A parse error.
    let broken = f.commit(&[(".codeflow/policy.json", "{")], &[absent]);
    f.tracking("main", broken);
    assert!(
        landed_policy::load(f.root()).is_err(),
        "a parse error refuses"
    );

    // The policy path holds a link, not a file.
    f.drop_path(".codeflow/policy.json");
    f.put(".codeflow/policy.json", 0o120_000, b"../elsewhere.json");
    let link = f.commit(&[], &[absent]);
    f.tracking("main", link);
    assert!(landed_policy::load(f.root()).is_err(), "a link refuses");

    // The tracking ref names an object this clone does not hold.
    std::fs::write(
        f.repo.path().join("refs/remotes/origin/main"),
        format!("{}\n", "1".repeat(40)),
    )
    .unwrap();
    assert!(
        landed_policy::load(f.root()).is_err(),
        "an object error refuses"
    );
}
