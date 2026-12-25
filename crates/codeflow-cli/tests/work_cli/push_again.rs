//! A claim whose push failed is completed by the same command, and by
//! nothing else: only the clone that recorded the claim, only while its
//! branch is untouched and no remote carries the task.
use super::{
    cli, fixture, git, pinned_review_fixture, standalone_branch, succeeds, text, with_bare_origin,
    write,
};
use std::io::{Read as _, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::process::Output;

const BRANCH: &str = "task/TSK-001-work-tsk-001";
const CLAIM_REF: &str = "refs/codeflow/claims/task/TSK-001-work-tsk-001";
const CLAIMED: &str = "already claimed by a visible branch";

fn claim(root: &Path) -> Output {
    cli(root, &["work", "claim", "TSK-001"], None)
}

fn executable(dir: &Path, name: &str, script: &str) {
    write(dir, name, script);
    std::fs::set_permissions(dir.join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A pre-push hook that notes each ref it is given and refuses the push
/// while a file named `refuse` lies beside it.
fn push_hook(root: &Path) -> tempfile::TempDir {
    let hooks = tempfile::tempdir().unwrap();
    let at = hooks.path().display();
    executable(
        hooks.path(),
        "pre-push",
        &format!(
            "#!/bin/sh\ncat >> '{at}/seen'\nif [ -e '{at}/refuse' ]; then echo 'address refused' >&2; exit 1; fi\n"
        ),
    );
    git(root, &["config", "core.hooksPath", &at.to_string()]);
    hooks
}

/// Claim while the hook refuses the push, then remove the cause.
fn failed_claim(root: &Path, hooks: &Path) -> Output {
    write(hooks, "refuse", "");
    let out = claim(root);
    assert!(!out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("address refused"), "{}", text(&out));
    std::fs::remove_file(hooks.join("refuse")).unwrap();
    out
}

fn on_origin(origin: &Path) -> String {
    git(
        origin,
        &["for-each-ref", "--format=%(objectname)", "refs/heads/task"],
    )
}

fn commit(root: &Path, name: &str) {
    write(root, name, "work\n");
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "feat: add work"]);
}

/// Another person's clone of the same remote.
fn colleague(origin: &Path) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(
        dir.path(),
        &["clone", "-q", origin.to_str().unwrap(), "work"],
    );
    let root = dir.path().join("work");
    git(&root, &["config", "user.name", "u"]);
    git(&root, &["config", "user.email", "u@example.test"]);
    dir
}

#[test]
fn a_failed_push_names_the_repeat_and_the_repeat_publishes_the_same_branch() {
    let dir = fixture();
    let root = dir.path();
    let origin = with_bare_origin(root);
    let hooks = push_hook(root);
    let failed = failed_claim(root, hooks.path());
    assert!(
        text(&failed).contains("once the cause is gone, run `codeflow work claim TSK-001`"),
        "{}",
        text(&failed)
    );
    assert_eq!(on_origin(origin.path()), "");
    let tip = git(root, &["rev-parse", BRANCH]);
    let recorded = git(root, &["rev-parse", CLAIM_REF]);
    // The target moves on meanwhile and gives the task another title; the
    // claim keeps its recorded base and its branch name.
    let path = "project-management/tasks/TSK-001.md";
    let planned = std::fs::read_to_string(root.join(path)).unwrap();
    let retitled = planned.replace("title: work TSK-001", "title: another title");
    assert_ne!(planned, retitled);
    write(root, path, &retitled);
    commit(root, "later.txt");
    git(root, &["push", "-q", "origin", "main"]);
    std::fs::remove_file(hooks.path().join("seen")).unwrap();

    let again = claim(root);
    succeeds(&again);
    assert!(
        text(&again).contains("pushed to origin"),
        "{}",
        text(&again)
    );
    assert!(text(&again).contains(&tip[..9]), "{}", text(&again));
    assert_eq!(on_origin(origin.path()), tip);
    assert_eq!(git(root, &["rev-parse", BRANCH]), tip);
    assert_eq!(git(root, &["rev-parse", CLAIM_REF]), recorded);
    let seen = std::fs::read_to_string(hooks.path().join("seen")).unwrap();
    assert!(seen.contains(BRANCH), "the hook saw the push: {seen}");

    let third = claim(root);
    assert!(!third.status.success(), "{}", text(&third));
    assert!(text(&third).contains(CLAIMED), "{}", text(&third));
}

/// Set up `state`, expect a refusal that says `reason` and changes nothing
/// at the remote, undo the state, and expect the repeat to publish: the
/// state alone was the cause of the refusal.
fn refused_only_while(reason: &str, state: impl Fn(&Path, &Path), undo: impl Fn(&Path, &Path)) {
    let dir = fixture();
    let root = dir.path();
    let origin = with_bare_origin(root);
    let hooks = push_hook(root);
    failed_claim(root, hooks.path());
    let tip = git(root, &["rev-parse", BRANCH]);
    state(root, origin.path());
    let before = on_origin(origin.path());
    let refused = claim(root);
    assert!(!refused.status.success(), "{}", text(&refused));
    assert!(text(&refused).contains(reason), "{}", text(&refused));
    assert_eq!(on_origin(origin.path()), before);
    undo(root, origin.path());
    succeeds(&claim(root));
    assert_eq!(on_origin(origin.path()), tip);
}

#[test]
fn a_branch_at_the_remote_refuses_the_repeat() {
    refused_only_while(
        CLAIMED,
        |_, origin| {
            git(origin, &["branch", BRANCH, "main"]);
        },
        |_, origin| {
            git(origin, &["branch", "-D", BRANCH]);
        },
    );
}

#[test]
fn a_claim_of_somebody_else_refuses_the_repeat() {
    refused_only_while(
        CLAIMED,
        |_, origin| {
            git(origin, &["branch", "task/TSK-001-other", "main"]);
        },
        |_, origin| {
            git(origin, &["branch", "-D", "task/TSK-001-other"]);
        },
    );
}

#[test]
fn a_branch_without_a_recorded_claim_refuses_the_repeat() {
    refused_only_while(
        CLAIMED,
        |root, _| {
            git(root, &["update-ref", "refs/kept", CLAIM_REF]);
            git(root, &["update-ref", "-d", CLAIM_REF]);
        },
        |root, _| {
            git(root, &["update-ref", CLAIM_REF, "refs/kept"]);
        },
    );
}

#[test]
fn a_branch_with_its_own_commit_refuses_the_repeat() {
    refused_only_while(
        CLAIMED,
        |root, _| {
            git(root, &["switch", "-q", BRANCH]);
            commit(root, "own.txt");
            git(root, &["switch", "-q", "main"]);
        },
        |root, _| {
            git(root, &["branch", "-f", BRANCH, &format!("{BRANCH}~1")]);
        },
    );
}

#[test]
fn a_remote_that_does_not_answer_refuses_the_repeat() {
    refused_only_while(
        "fetch origin failed",
        |root, origin| {
            let gone = origin.join("gone");
            git(
                root,
                &["remote", "set-url", "origin", gone.to_str().unwrap()],
            );
        },
        |root, origin| {
            git(
                root,
                &["remote", "set-url", "origin", origin.to_str().unwrap()],
            );
        },
    );
}

const STANDALONE: &str = "task/TSK-003-work-tsk-003";

/// A standalone claim whose push failed: its branch holds the commit that
/// adds the record.
fn failed_standalone_claim(root: &Path, hooks: &Path) {
    standalone_branch(root);
    write(hooks, "refuse", "");
    let out = cli(root, &["work", "claim", "TSK-003"], None);
    assert!(!out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("address refused"), "{}", text(&out));
    std::fs::remove_file(hooks.join("refuse")).unwrap();
    assert_eq!(git(root, &["branch", "--show-current"]), STANDALONE);
}

#[test]
fn a_standalone_claim_repeats_its_push_with_the_record_commit() {
    let dir = fixture();
    let root = dir.path();
    let origin = with_bare_origin(root);
    let hooks = push_hook(root);
    failed_standalone_claim(root, hooks.path());
    let tip = git(root, &["rev-parse", "HEAD"]);
    let again = cli(root, &["work", "claim", "TSK-003"], None);
    succeeds(&again);
    assert_eq!(on_origin(origin.path()), tip);
    assert_eq!(git(root, &["rev-parse", "HEAD"]), tip);
    let third = cli(root, &["work", "claim", "TSK-003"], None);
    assert!(!third.status.success(), "{}", text(&third));
    assert!(text(&third).contains(CLAIMED), "{}", text(&third));
}

/// A record edited after the claim, in the claim's own commit or in one more
/// and with or without a new title, is not published unseen. Nor is other
/// work in that commit.
#[test]
fn a_standalone_claim_with_a_later_change_is_refused_with_the_next_step() {
    let path = "project-management/tasks/TSK-003.md";
    for (file, old, new, amend) in [
        (path, "Work.", "Other work.", true),
        (path, "Work.", "Other work.", false),
        (path, "title: work TSK-003", "title: another title", true),
        ("code.txt", "", "work\n", true),
    ] {
        let dir = fixture();
        let root = dir.path();
        let origin = with_bare_origin(root);
        let hooks = push_hook(root);
        failed_standalone_claim(root, hooks.path());
        let before = std::fs::read_to_string(root.join(file)).unwrap_or_default();
        let after = if old.is_empty() {
            new.to_string()
        } else {
            before.replace(old, new)
        };
        assert_ne!(before, after);
        write(root, file, &after);
        git(root, &["add", "."]);
        if amend {
            git(root, &["commit", "-q", "--amend", "--no-edit"]);
        } else {
            git(root, &["commit", "-qm", "docs: edit the record"]);
        }
        let tip = git(root, &["rev-parse", "HEAD"]);
        let again = cli(root, &["work", "claim", "TSK-003"], None);
        let said = text(&again);
        assert!(!again.status.success(), "{file}, {new}: {said}");
        assert!(said.contains(CLAIMED), "{file}, {new}: {said}");
        assert!(
            said.contains(&format!("look first whether {STANDALONE} is on origin")),
            "{file}, {new}: {said}"
        );
        // A plain push could move a branch somebody else made meanwhile.
        assert!(!said.contains("git push"), "{file}, {new}: {said}");
        assert_eq!(on_origin(origin.path()), "", "{file}, {new}");
        assert_eq!(git(root, &["branch", "--show-current"]), STANDALONE);
        assert_eq!(git(root, &["rev-parse", "HEAD"]), tip);
    }
}

/// Work that was already in the claimed commit is not published by a repeat:
/// the commit has to add the record and nothing else.
#[test]
fn a_standalone_claim_whose_commit_holds_other_work_is_refused() {
    let dir = fixture();
    let root = dir.path();
    let origin = with_bare_origin(root);
    let hooks = push_hook(root);
    standalone_branch(root);
    write(root, "code.txt", "work\n");
    git(root, &["add", "."]);
    git(root, &["commit", "-q", "--amend", "--no-edit"]);
    write(hooks.path(), "refuse", "");
    let first = cli(root, &["work", "claim", "TSK-003"], None);
    assert!(!first.status.success(), "{}", text(&first));
    std::fs::remove_file(hooks.path().join("refuse")).unwrap();
    let again = cli(root, &["work", "claim", "TSK-003"], None);
    assert!(!again.status.success(), "{}", text(&again));
    assert!(text(&again).contains(CLAIMED), "{}", text(&again));
    assert_eq!(on_origin(origin.path()), "");
}

/// The target got other work after the claim failed. The claim's own base
/// still holds, so the repeat publishes the same commit.
#[test]
fn a_standalone_claim_repeats_after_the_target_moved_on() {
    let dir = fixture();
    let root = dir.path();
    let origin = with_bare_origin(root);
    let hooks = push_hook(root);
    failed_standalone_claim(root, hooks.path());
    let tip = git(root, &["rev-parse", "HEAD"]);
    let other = colleague(origin.path());
    let theirs = other.path().join("work");
    commit(&theirs, "unrelated.txt");
    git(&theirs, &["push", "-q", "origin", "main"]);
    succeeds(&cli(root, &["work", "claim", "TSK-003"], None));
    assert_eq!(on_origin(origin.path()), tip);
}

/// A folder with a program named `git` that runs the shell command `first`
/// before each push and is the real git otherwise.
fn git_that_runs_before_a_push(first: &str) -> tempfile::TempDir {
    let found = std::process::Command::new("sh")
        .args(["-c", "command -v git"])
        .output()
        .unwrap();
    let real = String::from_utf8(found.stdout).unwrap();
    let real = real.trim();
    let bin = tempfile::tempdir().unwrap();
    executable(
        bin.path(),
        "git",
        &format!("#!/bin/sh\nfor arg do\n if [ \"$arg\" = push ]; then {first}; fi\ndone\nexec '{real}' \"$@\"\n"),
    );
    bin
}

/// Another worktree moves the branch after the claim judged it: the commit
/// that was judged goes out, and the answer names that commit.
#[test]
fn a_branch_that_moves_before_the_push_publishes_the_judged_commit() {
    for repeat in [false, true] {
        let dir = fixture();
        let root = dir.path();
        let origin = with_bare_origin(root);
        let hooks = push_hook(root);
        if repeat {
            failed_claim(root, hooks.path());
        }
        let judged = git(root, &["rev-parse", "main"]);
        git(root, &["switch", "-qc", "other"]);
        commit(root, "unseen.txt");
        let unseen = git(root, &["rev-parse", "HEAD"]);
        git(root, &["switch", "-q", "main"]);
        let bin = git_that_runs_before_a_push(&format!(
            "git -C '{}' update-ref refs/heads/{BRANCH} {unseen}",
            root.display()
        ));
        let out = cli(root, &["work", "claim", "TSK-001"], Some(bin.path()));
        succeeds(&out);
        assert_eq!(git(root, &["rev-parse", BRANCH]), unseen);
        assert_eq!(on_origin(origin.path()), judged, "repeat: {repeat}");
        assert!(text(&out).contains(&judged[..9]), "{}", text(&out));
    }
}

/// A released claim is over, although a release that did not ask `origin`
/// keeps its claim ref: a branch made again by hand is not that claim.
#[test]
fn a_released_claim_is_not_repeated() {
    // Released here after its push failed.
    let dir = fixture();
    let root = dir.path();
    let origin = with_bare_origin(root);
    let hooks = push_hook(root);
    failed_claim(root, hooks.path());
    let tip = git(root, &["rev-parse", BRANCH]);
    succeeds(&cli(root, &["work", "release", "TSK-001"], None));
    git(root, &["rev-parse", "--verify", CLAIM_REF]);
    git(root, &["branch", BRANCH, &tip]);
    let again = claim(root);
    assert!(!again.status.success(), "{}", text(&again));
    assert!(text(&again).contains(CLAIMED), "{}", text(&again));
    assert_eq!(on_origin(origin.path()), "");
    // Without that branch the task can be claimed anew.
    git(root, &["branch", "-D", BRANCH]);
    succeeds(&claim(root));

    // Published, then its branch at the remote was deleted by somebody else.
    git(origin.path(), &["branch", "-D", BRANCH]);
    let again = claim(root);
    assert!(!again.status.success(), "{}", text(&again));
    assert!(text(&again).contains(CLAIMED), "{}", text(&again));
    assert_eq!(on_origin(origin.path()), "");
}

/// The command a failed claim names between backticks, without `codeflow`.
fn named_command(failed: &Output) -> Vec<String> {
    let said = text(failed);
    let (_, rest) = said.split_once("run `codeflow ").expect(&said);
    let (command, _) = rest.split_once('`').unwrap();
    command.split(' ').map(str::to_string).collect()
}

#[test]
fn a_failed_push_names_the_repeat_with_its_pins() {
    let (dir, bin, pin) = pinned_review_fixture("block");
    let root = dir.path();
    let origin = with_bare_origin(root);
    let hooks = push_hook(root);
    write(hooks.path(), "refuse", "");
    let on = format!("TSK-001@{pin}");
    let args = ["work", "claim", "TSK-002", "--on", &on];
    let failed = cli(root, &args, Some(bin.path()));
    assert!(!failed.status.success(), "{}", text(&failed));
    assert!(
        text(&failed).contains("address refused"),
        "{}",
        text(&failed)
    );
    std::fs::remove_file(hooks.path().join("refuse")).unwrap();
    let named = named_command(&failed);
    assert_eq!(named, args);
    let named: Vec<&str> = named.iter().map(String::as_str).collect();
    succeeds(&cli(root, &named, Some(bin.path())));
    assert_eq!(on_origin(origin.path()), pin);
}

/// A web server on this machine that asks everybody to sign in.
fn server_that_wants_a_sign_in() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut request = Vec::new();
            let mut byte = [0; 1];
            while !request.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
                request.push(byte[0]);
            }
            let _ = stream.write_all(
                b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"test\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
        }
    });
    format!("http://{address}/work.git")
}

/// The journey of a push that cannot sign in: the claim fails, keeps its
/// branch and names the command that finishes it once there is access.
#[test]
fn a_push_that_cannot_sign_in_keeps_the_branch_and_the_named_command_finishes() {
    let dir = fixture();
    let root = dir.path();
    let origin = with_bare_origin(root);
    let server = server_that_wants_a_sign_in();
    git(root, &["config", "remote.origin.pushurl", &server]);
    // Nothing on this machine may answer for the person: no proxy, no saved
    // sign-in, and a question for one gets an empty answer.
    git(root, &["config", "http.proxy", ""]);
    git(root, &["config", "credential.helper", ""]);
    git(root, &["config", "core.askPass", "true"]);
    let failed = claim(root);
    assert_eq!(failed.status.code(), Some(1), "{}", text(&failed));
    assert!(
        text(&failed).contains("Authentication failed"),
        "{}",
        text(&failed)
    );
    assert_eq!(on_origin(origin.path()), "");
    let kept = git(root, &["rev-parse", BRANCH]);

    git(root, &["config", "--unset", "remote.origin.pushurl"]);
    let named = named_command(&failed);
    let named: Vec<&str> = named.iter().map(String::as_str).collect();
    let again = cli(root, &named, None);
    assert_eq!(again.status.code(), Some(0), "{}", text(&again));
    assert_eq!(on_origin(origin.path()), kept);
}

/// Two people repeat a failed claim at the same moment: one gets the task.
#[test]
fn two_people_who_repeat_at_once_get_one_claim() {
    let dir = fixture();
    let first = dir.path();
    let origin = with_bare_origin(first);
    let other = colleague(origin.path());
    let second = other.path().join("work");
    let first_hooks = push_hook(first);
    let second_hooks = push_hook(&second);
    failed_claim(first, first_hooks.path());
    failed_claim(&second, second_hooks.path());
    let (one, two) = std::thread::scope(|scope| {
        let one = scope.spawn(|| claim(first));
        let two = scope.spawn(|| claim(&second));
        (one.join().unwrap(), two.join().unwrap())
    });
    assert_ne!(
        one.status.success(),
        two.status.success(),
        "{}\n{}",
        text(&one),
        text(&two)
    );
    assert_eq!(on_origin(origin.path()).lines().count(), 1);
}

/// The other person's push lands after this claim listed the remote: just
/// before this push connects, where git finds the same commit and reports
/// success, or while it runs. Neither counts as this claim's push.
#[test]
fn a_push_that_somebody_else_made_first_is_not_this_claim() {
    for before_connecting in [true, false] {
        let dir = fixture();
        let root = dir.path();
        let origin = with_bare_origin(root);
        let main = git(root, &["rev-parse", "main"]);
        let theirs = format!(
            "git --git-dir='{}' update-ref refs/heads/{BRANCH} {main}",
            origin.path().display()
        );
        let hooks = push_hook(root);
        let bin = before_connecting.then(|| git_that_runs_before_a_push(&theirs));
        if !before_connecting {
            executable(hooks.path(), "pre-push", &format!("#!/bin/sh\n{theirs}\n"));
        }
        let bin = bin.as_ref().map(tempfile::TempDir::path);
        let out = cli(root, &["work", "claim", "TSK-001"], bin);
        assert!(!out.status.success(), "{before_connecting}: {}", text(&out));
        assert_eq!(on_origin(origin.path()), main);
        let again = claim(root);
        assert!(!again.status.success(), "{}", text(&again));
        assert!(text(&again).contains(CLAIMED), "{}", text(&again));
    }
}
