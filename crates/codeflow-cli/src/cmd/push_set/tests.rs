use super::*;

#[cfg(unix)]
#[test]
fn r20_git_absence_statuses_are_command_specific() {
    use std::os::unix::process::ExitStatusExt;
    for args in [
        vec!["merge-base", "--independent", "HEAD"],
        vec!["rev-parse", "--is-shallow-repository"],
        vec!["config", "--list"],
    ] {
        let output = std::process::Output {
            status: std::process::ExitStatus::from_raw(1 << 8),
            stdout: Vec::new(),
            stderr: Vec::new(),
        };
        assert!(git_answer(&args, output).is_err(), "{args:?}");
    }
}

#[cfg(unix)]
#[test]
fn r20_documented_absence_and_success_remain_supported() {
    use std::os::unix::process::ExitStatusExt;
    for args in [
        vec!["merge-base", "first", "second"],
        vec!["merge-base", "--is-ancestor", "first", "second"],
        vec!["rev-parse", "--verify", "--quiet", "HEAD^{commit}"],
        vec!["config", "--get", "remote.upstream.url"],
        vec!["config", "--bool", "core.sparseCheckout"],
        vec!["config", "-z", "--get-all", "remote.origin.fetch"],
    ] {
        for code in [1, 128] {
            let output = std::process::Output {
                status: std::process::ExitStatus::from_raw(code << 8),
                stdout: Vec::new(),
                stderr: Vec::new(),
            };
            let answer = git_answer(&args, output);
            if code == 1 {
                assert_eq!(answer, Ok(None), "{args:?}");
            } else {
                assert!(answer.is_err(), "{args:?}");
            }
        }
    }
    let oid = format!("{}\n", "a".repeat(40));
    assert_eq!(
        git_answer(
            &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"],
            std::process::Output {
                status: std::process::ExitStatus::from_raw(0),
                stdout: oid.as_bytes().to_vec(),
                stderr: Vec::new(),
            }
        ),
        Ok(Some(oid))
    );
}

#[cfg(unix)]
#[test]
fn r20_revision_success_requires_an_object_id() {
    use std::os::unix::process::ExitStatusExt;
    for stdout in [Vec::new(), b"not-an-object-id\n".to_vec()] {
        let output = std::process::Output {
            status: std::process::ExitStatus::from_raw(0),
            stdout,
            stderr: Vec::new(),
        };
        assert!(git_answer(
            &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"],
            output
        )
        .is_err());
    }
}

struct SelectedRange {
    base: String,
    note: Option<Finding>,
    notices: Vec<String>,
}

struct History {
    local: tempfile::TempDir,
    remote: tempfile::TempDir,
}

impl History {
    fn new() -> Self {
        let history = Self {
            local: tempfile::tempdir().unwrap(),
            remote: tempfile::tempdir().unwrap(),
        };
        history.git(&["init", "-q", "-b", "main"]);
        history.git(&["config", "user.name", "Test"]);
        history.git(&["config", "user.email", "test@example.invalid"]);
        history.commit("base.txt", "base", "chore: base");
        history.commit(
            "project-management/epics/EPC-001.md",
            "---\nid: EPC-001\ntitle: Work\nstatus: planning\nwork_type: feat\nspecs: []\ncreated: 2026-10-16\n---\n",
            "docs: plan the epic",
        );
        history.commit(
            "project-management/tasks/TSK-002.md",
            "---\nid: TSK-002\nepic_id: EPC-001\nintegration_target: integration/EPC-001-line\n---\n",
            "docs: bind the epic line",
        );
        command(
            history.remote.path(),
            &["init", "--bare", "-q", "-b", "main"],
        );
        history.advertise("main", "main");
        history
    }

    fn git(&self, args: &[&str]) -> String {
        command(self.local.path(), args)
    }

    fn commit(&self, path: &str, text: &str, message: &str) -> String {
        let file = self.local.path().join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
        self.git(&["add", path]);
        self.git(&["commit", "-q", "-m", message]);
        self.git(&["rev-parse", "HEAD"])
    }

    fn advertise(&self, revision: &str, branch: &str) {
        command(
            self.remote.path(),
            &[
                "fetch",
                "-q",
                self.local.path().to_str().unwrap(),
                &format!("{revision}:refs/heads/{branch}"),
            ],
        );
    }

    fn task(&self, target: &str) {
        self.commit(
            "project-management/tasks/TSK-001.md",
            &format!("---\nid: TSK-001\nepic_id: EPC-001\nintegration_target: {target}\n---\n"),
            "chore: record target",
        );
    }

    fn range(&self, branch: &str, head: &str, old: &str) -> SelectedRange {
        self.try_range(branch, head, old).unwrap()
    }

    fn try_range(&self, branch: &str, head: &str, old: &str) -> Result<SelectedRange, String> {
        let listing = OnceCell::new();
        let advertised = OnceCell::new();
        let answer = OnceCell::new();
        let anchor = OnceCell::new();
        let fetch_failed = OnceCell::new();
        let destination = Destination {
            limits: codeflow_core::git::remote_query::QueryLimits::default(),
            listing: &listing,
            answer: &answer,
            anchor: &anchor,
            fetch_failed: &fetch_failed,
            fork: None,
            url: self.remote.path().to_str(),
            advertised: &advertised,
            namespace: None,
            tracking: None,
            policy: &GitPolicy::default(),
        };
        let pushed = PushRef {
            local_ref: format!("refs/heads/{branch}"),
            local_sha: head.to_string(),
            remote_ref: format!("refs/heads/{branch}"),
            remote_sha: old.to_string(),
        };
        let mut notices = Vec::new();
        let RangeBase { base, note } =
            range_base(self.local.path(), &pushed, &destination, &mut notices)?
                .ok_or("no range")?;
        Ok(SelectedRange {
            base,
            note,
            notices,
        })
    }
}

fn command(root: &Path, args: &[&str]) -> String {
    let out = codeflow_core::git::command()
        .args(args)
        .current_dir(root)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

const NEW: &str = "0000000000000000000000000000000000000000";

#[test]
fn push_set_declared_advertisements_require_eligibility_and_protected_tip_agreement() {
    for (target, same_tip) in [
        ("master", true),
        ("master", false),
        ("integration/EPC-999-decoy", false),
    ] {
        let h = History::new();
        let base = h.git(&["rev-parse", "main"]);
        h.git(&["checkout", "-q", "-b", "task/TSK-001-change"]);
        h.task(target);
        let hidden = h.commit("earlier", "earlier", "fix: earlier work");
        h.advertise(if same_tip { &base } else { &hidden }, target);
        let head = h.commit("later", "later", "fix: later work");
        let range = h.range("task/TSK-001-change", &head, NEW);
        assert_eq!(range.base, base, "{target}, same_tip={same_tip}");
        let selected = if same_tip { target } else { "main" };
        assert!(
            range
                .notices
                .iter()
                .any(|text| text.contains(&format!("uses advertised target '{selected}'"))),
            "{:?}",
            range.notices
        );
    }
}

#[test]
fn push_set_landing_extends_advertised_line_not_first_boundary() {
    for branch in ["integration/EPC-001-line", "main"] {
        let h = History::new();
        let old = h.git(&["rev-parse", "HEAD"]);
        h.advertise(&old, branch);
        h.git(&["checkout", "-q", "-b", "task/a"]);
        h.commit("a", "a", "feat: a");
        h.advertise("HEAD", "task/a");
        h.git(&["checkout", "-q", "-b", "task/b", &old]);
        h.commit("b", "b", "feat: b");
        h.advertise("HEAD", "task/b");
        h.git(&["checkout", "-q", "-b", "candidate", &old]);
        h.git(&["merge", "--no-ff", "-m", "feat: land a", "task/a"]);
        h.git(&["merge", "--no-ff", "-m", "feat: land b", "task/b"]);
        let head = h.git(&["rev-parse", "HEAD"]);
        assert_eq!(h.range(branch, &head, &old).base, old, "{branch}");
    }
}

#[test]
fn push_set_task_that_merged_line_uses_target_not_previous_push() {
    let h = History::new();
    h.git(&["checkout", "-q", "-b", "integration/EPC-001-line"]);
    h.task("integration/EPC-001-line");
    h.advertise("HEAD", "integration/EPC-001-line");
    h.git(&["checkout", "-q", "-b", "task/TSK-001-change"]);
    let old = h.commit("own", "own", "feat: own work");
    h.advertise(&old, "task/TSK-001-change");
    h.git(&["checkout", "-q", "integration/EPC-001-line"]);
    let target = h.commit("line", "line", "feat: line advances");
    h.advertise(&target, "integration/EPC-001-line");
    h.git(&["checkout", "-q", "task/TSK-001-change"]);
    h.git(&[
        "merge",
        "--no-ff",
        "-m",
        "feat: incorporate line",
        "integration/EPC-001-line",
    ]);
    let head = h.git(&["rev-parse", "HEAD"]);
    // A different checkout and an uncommitted target must not change the push.
    h.git(&["checkout", "-q", "main"]);
    let path = h.local.path().join("project-management/tasks/TSK-001.md");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, "---\nid: TSK-001\nintegration_target: main\n---\n").unwrap();
    let range = h.range("task/TSK-001-change", &head, &old);
    assert_eq!(range.base, target);
    assert!(range
        .notices
        .iter()
        .any(|text| text.contains("integration/EPC-001-line")));
}

#[test]
fn push_set_new_task_with_multiple_boundaries_uses_declared_target() {
    let h = History::new();
    let target = h.git(&["rev-parse", "HEAD"]);
    h.advertise(&target, "integration/EPC-001-line");
    h.git(&["checkout", "-q", "-b", "sibling"]);
    h.commit("sibling", "sibling", "feat: sibling");
    h.advertise("HEAD", "task/sibling");
    h.git(&["checkout", "-q", "-b", "task/TSK-001-change", &target]);
    h.task("integration/EPC-001-line");
    h.git(&["merge", "--no-ff", "-m", "feat: use sibling", "sibling"]);
    let head = h.git(&["rev-parse", "HEAD"]);
    let range = h.range("task/TSK-001-change", &head, NEW);
    assert_eq!(range.base, target);
    assert!(range
        .notices
        .iter()
        .any(|text| text.contains("integration/EPC-001-line")));
}

#[test]
fn push_set_target_base_keeps_every_destination_missing_commit() {
    let h = History::new();
    let common = h.git(&["rev-parse", "HEAD"]);
    h.git(&["checkout", "-q", "-b", "integration/EPC-001-line"]);
    let advertised = h.commit("line", "line", "feat: target diverges");
    h.advertise(&advertised, "integration/EPC-001-line");
    h.git(&["checkout", "-q", "-b", "task/TSK-001-change", &common]);
    h.task("integration/EPC-001-line");
    let missing = h.commit("missing", "missing", "Invalid commit subject");
    let head = h.commit("later", "later", "feat: later work");
    let range = h.range("task/TSK-001-change", &head, NEW);
    assert_eq!(range.base, common);
    // Cutting at the pushed branch's own earlier commit would lose this defect.
    assert!(!h
        .git(&["rev-list", &format!("{missing}..{head}")])
        .lines()
        .any(|s| s == missing));
    let checked = h.git(&["rev-list", &format!("{}..{head}", range.base)]);
    let absent = h.git(&["rev-list", &head, "--not", &advertised, &common]);
    assert!(checked.lines().any(|s| s == missing));
    assert!(absent.lines().all(|s| checked.lines().any(|c| c == s)));
    h.git(&["merge-base", "--is-ancestor", &range.base, &advertised]);
    assert!(range
        .notices
        .iter()
        .any(|text| text.contains("integration/EPC-001-line")));
}

#[test]
fn push_set_undeclared_branch_keeps_advertised_history_fallback() {
    for branch in ["feat/change", "plan/change", "task/TSK-001-change"] {
        for existing in [false, true] {
            let h = History::new();
            let line = h.commit("line", "line", "Legacy line subject.");
            h.advertise(&line, "integration/EPC-001-line");
            h.git(&["checkout", "-q", "-b", branch]);
            let old = h.commit("old", "old", "feat: first push");
            if existing {
                h.advertise(&old, branch);
            }
            let head = h.commit("new", "new", "feat: next push");
            let range = h.range(branch, &head, if existing { &old } else { NEW });
            assert_eq!(
                range.base,
                if existing { old } else { line },
                "{branch} existing={existing}"
            );
            assert!(range.note.is_none());
        }
    }
}

#[test]
fn push_set_line_rewrites_keep_advertised_history_fallback() {
    for branch in ["main", "integration/EPC-001-line"] {
        let h = History::new();
        let common = h.git(&["rev-parse", "HEAD"]);
        let old = h.commit("old", "old", "feat: old line");
        h.advertise(&old, branch);
        h.git(&["checkout", "-q", "-b", "rewrite", &common]);
        let head = h.commit("new", "new", "feat: rewritten line");
        let range = h.range(branch, &head, &old);
        assert_eq!(range.base, common);
        let note = range.note.unwrap().text;
        assert!(note.contains("rewrites the destination"));
        assert!(!note.contains("uses advertised target"));
    }
}

#[test]
fn push_set_rejected_task_targets_keep_the_destination_default() {
    for target in ["integration/missing", "HEAD~1"] {
        let h = History::new();
        h.git(&["checkout", "-q", "-b", "task/TSK-001-change"]);
        h.task(target);
        let old = h.commit("old", "old", "feat: first push");
        h.advertise(&old, "task/TSK-001-change");
        let head = h.commit("new", "new", "feat: next push");
        let range = h.range("task/TSK-001-change", &head, &old);
        assert_eq!(range.base, h.git(&["rev-parse", "main"]));
        assert!(range.note.is_none());
    }
}

#[test]
fn push_set_resolves_qualified_task_target_names() {
    for target in [
        "refs/heads/integration/EPC-001-line",
        "refs/remotes/dest/integration/EPC-001-line",
        "origin/integration/EPC-001-line",
    ] {
        let h = History::new();
        let base = h.git(&["rev-parse", "HEAD"]);
        h.advertise(&base, "integration/EPC-001-line");
        h.git(&["checkout", "-q", "-b", "task/TSK-001-change"]);
        h.task(target);
        let head = h.git(&["rev-parse", "HEAD"]);
        let range = h.range("task/TSK-001-change", &head, NEW);
        assert_eq!(range.base, base);
        assert!(range
            .notices
            .iter()
            .any(|text| text.contains("advertised target 'integration/EPC-001-line'")));
    }
}

#[test]
fn push_set_task_target_ignores_unrelated_malformed_records() {
    let h = History::new();
    let base = h.commit("line", "line", "feat: line");
    h.advertise(&base, "integration/EPC-001-line");
    h.git(&["checkout", "-q", "-b", "task/TSK-001-change"]);
    h.task("integration/EPC-001-line");
    let head = h.commit(
        "project-management/tasks/TSK-002.md",
        "malformed",
        "docs: unrelated record",
    );
    let range = h.range("task/TSK-001-change", &head, NEW);
    assert_eq!(range.base, base);
    assert!(range
        .notices
        .iter()
        .any(|text| text.contains("advertised target 'integration/EPC-001-line'")));
}

#[test]
fn r16_push_set_unreadable_task_target_refuses() {
    let h = History::new();
    h.git(&["checkout", "-q", "-b", "task/TSK-001-change"]);
    let old = h.commit("old", "old", "feat: first push");
    h.advertise(&old, "task/TSK-001-change");
    let head = h.commit(
        "project-management/tasks/TSK-001.md",
        "malformed",
        "docs: unreadable target",
    );
    assert!(h.try_range("task/TSK-001-change", &head, &old).is_err());
}

#[test]
fn push_set_clean_target_note_has_no_remedy_and_rewrite_uses_its_own() {
    let h = History::new();
    h.task("main");
    let target = h.git(&["rev-parse", "HEAD"]);
    h.advertise(&target, "main");
    h.git(&["checkout", "-q", "-b", "task/TSK-001-change"]);
    let old = h.commit("old", "old", "feat: first work");
    h.advertise(&old, "task/TSK-001-change");
    let clean = h.range("task/TSK-001-change", &old, NEW);
    assert!(clean.note.is_none());
    assert!(clean
        .notices
        .iter()
        .any(|text| text.contains("uses advertised target 'main'")));
    h.git(&["checkout", "-q", "-b", "rewrite", &target]);
    let head = h.commit("rewrite", "rewrite", "feat: replacement work");
    let rewrite = h.range("task/TSK-001-change", &head, &old);
    assert_eq!(rewrite.base, target);
    assert_eq!(rewrite.note.unwrap().remedy, remedy::PUSH_REWRITE.remedy());
}

#[test]
fn push_set_unfetched_declared_target_is_named_without_fetching() {
    let h = History::new();
    h.task("integration/EPC-001-line");
    h.advertise("HEAD", "integration/EPC-001-line");
    h.git(&["checkout", "-q", "-b", "task/TSK-001-change"]);
    let old = h.commit("old", "old", "feat: first work");
    h.advertise(&old, "task/TSK-001-change");
    let other = tempfile::tempdir().unwrap();
    codeflow_fixture::clone(other.path(), h.remote.path().to_str().unwrap(), ".")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .run();
    command(other.path(), &["config", "user.name", "Test"]);
    command(
        other.path(),
        &["config", "user.email", "test@example.invalid"],
    );
    command(
        other.path(),
        &["checkout", "-q", "integration/EPC-001-line"],
    );
    std::fs::write(other.path().join("advance"), "advance").unwrap();
    command(other.path(), &["add", "advance"]);
    command(
        other.path(),
        &["commit", "-q", "-m", "feat: advance remote line"],
    );
    let tip = command(other.path(), &["rev-parse", "HEAD"]);
    command(
        h.remote.path(),
        &[
            "fetch",
            "-q",
            other.path().to_str().unwrap(),
            "HEAD:refs/heads/integration/EPC-001-line",
        ],
    );
    let head = h.commit("new", "new", "feat: next work");
    let range = h.range("task/TSK-001-change", &head, &old);
    assert_eq!(range.base, old);
    assert!(range.notices.iter().any(|text| text
        .contains("declared target 'integration/EPC-001-line'")
        && text.contains(&tip)
        && text.contains("not fetched here")));
    assert!(!is_commit(h.local.path(), &tip).unwrap());

    // With no usable advertised tip, the range stays unresolved but its
    // missing-target notice must still reach the caller.
    for branch in ["main", "task/TSK-001-change"] {
        command(
            h.remote.path(),
            &["update-ref", "-d", &format!("refs/heads/{branch}")],
        );
    }
    // Keep the advertisement well formed while its only commit is unfetched.
    command(
        h.remote.path(),
        &[
            "symbolic-ref",
            "HEAD",
            "refs/heads/integration/EPC-001-line",
        ],
    );
    let listing = OnceCell::new();
    let advertised = OnceCell::new();
    let answer = OnceCell::new();
    let anchor = OnceCell::new();
    let fetch_failed = OnceCell::new();
    let destination = Destination {
        limits: codeflow_core::git::remote_query::QueryLimits::default(),
        listing: &listing,
        answer: &answer,
        anchor: &anchor,
        fetch_failed: &fetch_failed,
        fork: None,
        url: h.remote.path().to_str(),
        advertised: &advertised,
        namespace: None,
        tracking: None,
        policy: &GitPolicy::default(),
    };
    let pushed = PushRef {
        local_ref: "refs/heads/task/TSK-001-change".into(),
        local_sha: head,
        remote_ref: "refs/heads/task/TSK-001-change".into(),
        remote_sha: NEW.into(),
    };
    let mut notices = Vec::new();
    assert!(
        range_base(h.local.path(), &pushed, &destination, &mut notices)
            .unwrap()
            .is_none()
    );
    assert!(notices
        .iter()
        .any(|text| text.contains(&tip) && text.contains("not fetched here")));
    assert!(!is_commit(h.local.path(), &tip).unwrap());
}

#[test]
fn r15_tracking_namespace_preserves_config_bytes() {
    let history = History::new();
    history.git(&[
        "config",
        "remote.fixture.fetch",
        "+refs/heads/*:refs/remotes/fixture/*\u{a0}",
    ]);
    assert_eq!(
        tracking_namespace(history.local.path(), "fixture").unwrap(),
        None
    );
}
#[cfg(unix)]
#[test]
fn r17_remote_query_exit_codes_keep_absence_distinct() {
    use std::os::unix::process::ExitStatusExt;
    let output = |code| std::process::Output {
        status: std::process::ExitStatus::from_raw(code << 8),
        stdout: Vec::new(),
        stderr: Vec::new(),
    };
    assert_eq!(
        git_answer(&["remote", "get-url", "missing"], output(2)),
        Ok(None)
    );
    for code in [1, 3, 128] {
        assert!(git_answer(&["remote", "get-url", "missing"], output(code)).is_err());
    }
    assert!(git_answer(&["remote", "update"], output(2)).is_err());
}

#[test]
fn r22_missing_binary_blocks_even_when_push_gate_is_off() {
    let dir = tempfile::tempdir().unwrap();
    let policy = GitPolicy {
        test_gate_on_push: codeflow_core::hooks::PolicyLevel::Off,
        ..GitPolicy::default()
    };
    let refs = git_hook::parse_push_refs(&format!(
        "refs/heads/feat/test {} refs/heads/feat/test {}\n",
        "a".repeat(40),
        "b".repeat(40)
    ));
    let mut report = StageReport::default();
    run_checked_with_binary(dir.path(), &policy, &refs, None, None, &mut report, || {
        Err(std::io::Error::other("binary location unavailable"))
    })
    .unwrap();
    assert!(codeflow_core::hooks::any_blocking(&report.violations));
    assert!(report.violations[0]
        .message
        .contains("binary location unavailable"));
}

#[test]
fn r22_empty_push_set_does_not_require_a_binary() {
    let dir = tempfile::tempdir().unwrap();
    let mut report = StageReport::default();
    run_checked_with_binary(
        dir.path(),
        &GitPolicy::default(),
        &[],
        None,
        None,
        &mut report,
        || panic!("an empty push set has no checks to launch"),
    )
    .unwrap();
    assert!(report.violations.is_empty());
}

#[test]
fn r22_release_preflight_errors_are_precise_nonblocking_notes() {
    let dir = tempfile::tempdir().unwrap();
    let refs = git_hook::parse_push_refs(&format!(
        "refs/heads/feat/test {} refs/heads/feat/test {}\n",
        "a".repeat(40),
        "b".repeat(40)
    ));
    let exe = std::env::current_exe().unwrap();
    let run = |root: &Path| {
        let mut report = StageReport::default();
        release_preflight(
            &exe,
            root,
            &refs[0],
            "origin",
            &GitPolicy::default(),
            &mut report,
            &mut Vec::new(),
        );
        assert!(report.violations.is_empty());
        assert_eq!(report.notes.len(), 1);
        let note = report.notes[0].line("codeflow", "note");
        assert!(note.contains("could not complete"), "{note}");
        assert!(note.contains("the pull request job checks it"), "{note}");
        note
    };
    // The process cannot launch from an absent working directory.
    let note = run(&dir.path().join("absent"));
    assert!(note.contains("python3 scripts/release.py"), "{note}");
    std::fs::create_dir(dir.path().join("scripts")).unwrap();
    std::fs::write(dir.path().join("scripts/release.py"), "print('not JSON')\n").unwrap();
    let note = run(dir.path());
    assert!(note.contains("preflight printed no result"), "{note}");
    std::fs::write(
        dir.path().join("scripts/release.py"),
        "import sys\nprint('preflight failure', file=sys.stderr)\nsys.exit(3)\n",
    )
    .unwrap();
    let note = run(dir.path());
    assert!(note.contains("preflight failure"), "{note}");
    // The unsuccessful status is named beside the script's own text.
    assert!(note.contains("exited with code 3"), "{note}");
    // With no text, the status alone is the diagnostic.
    std::fs::write(
        dir.path().join("scripts/release.py"),
        "import sys\nsys.exit(4)\n",
    )
    .unwrap();
    let note = run(dir.path());
    assert!(note.contains("exited with code 4"), "{note}");
}

#[test]
fn r22_release_preflight_valid_empty_notes_stay_clear() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("scripts")).unwrap();
    std::fs::write(
        dir.path().join("scripts/release.py"),
        "print('{\"status\":\"ok\",\"notes\":[]}')\n",
    )
    .unwrap();
    let refs = git_hook::parse_push_refs(&format!(
        "refs/heads/feat/test {} refs/heads/feat/test {}\n",
        "a".repeat(40),
        "b".repeat(40)
    ));
    let mut report = StageReport::default();
    release_preflight(
        &std::env::current_exe().unwrap(),
        dir.path(),
        &refs[0],
        "origin",
        &GitPolicy::default(),
        &mut report,
        &mut Vec::new(),
    );
    assert!(report.notes.is_empty());
    assert!(report.violations.is_empty());
}

#[test]
fn round_two_hook_and_local_plans_use_the_same_epic_target() {
    let line = "integration/EPC-001-outcome";
    let branch = "plan/EPC-001-next";
    // Bound by records on the protected branch, then by none.
    for (bound, expected) in [(true, line), (false, "main")] {
        let h = History::new();
        if bound {
            h.commit(
                "project-management/epics/EPC-001.md",
                "---\nid: EPC-001\ntitle: Outcome\nstatus: planning\nwork_type: feat\nspecs: []\ncreated: 2026-10-06\n---\n\n# Outcome\n",
                "docs: plan the epic",
            );
            h.commit(
                "project-management/tasks/TSK-001.md",
                &format!("---\nid: TSK-001\nepic_id: EPC-001\ntitle: Work\nstatus: todo\nwork_type: feat\nspecs: []\ndepends_on: []\nintegration_target: {line}\ncreated: 2026-10-06\n---\n\n# Work\n"),
                "docs: plan the task",
            );
        }
        h.git(&["branch", line]);
        let head = h.git(&["rev-parse", "HEAD"]);
        let pushed = PushRef {
            local_ref: format!("refs/heads/{branch}"),
            local_sha: head.clone(),
            remote_ref: format!("refs/heads/{branch}"),
            remote_sha: NEW.into(),
        };
        let judged = Judged::Target {
            target: "main".into(),
            tip: head,
            policy: Box::default(),
            defaults: false,
        };
        let mut report = StageReport::default();
        let (listing, advertised, answer, anchor, fetch_failed) = (
            OnceCell::new(),
            OnceCell::new(),
            OnceCell::new(),
            OnceCell::new(),
            OnceCell::new(),
        );
        let destination = Destination {
            limits: codeflow_core::git::remote_query::QueryLimits::default(),
            listing: &listing,
            answer: &answer,
            anchor: &anchor,
            fetch_failed: &fetch_failed,
            fork: None,
            url: None,
            advertised: &advertised,
            namespace: None,
            tracking: None,
            policy: &GitPolicy::default(),
        };
        let target = ci_target(
            h.local.path(),
            &pushed,
            branch,
            &judged,
            &destination,
            &mut report,
        )
        .unwrap();
        assert_eq!(target.as_deref(), Some(expected), "{:?}", report.status);
        assert_eq!(
            report
                .status
                .iter()
                .any(|line| line.contains("destination's default")),
            !bound,
            "{:?}",
            report.status
        );
    }
}

#[cfg(unix)]
#[test]
fn round_two_hook_supplied_ci_context_errors_keep_their_block() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("ci-fixture");
    std::fs::write(&exe, "#!/bin/sh\nexit 2\n").unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    let policy = GitPolicy {
        test_gate_on_push: codeflow_core::hooks::PolicyLevel::Warn,
        ..Default::default()
    };
    let mut report = StageReport::default();
    run_check_with(
        &exe,
        dir.path(),
        &["ci", "--run-level", "warn", "--into=main"],
        None,
        &policy,
        &mut report,
        &mut Vec::new(),
    );
    assert_eq!(report.violations.len(), 1);
    assert_eq!(
        report.violations[0].level,
        codeflow_core::hooks::PolicyLevel::Block
    );
}

/// Runs `script` as the check binary under a push gate at `gate`, with
/// `--run-level` for a range check or without it, and returns the one
/// violation it leaves.
#[cfg(unix)]
fn unfinished_check(
    script: Option<&str>,
    gate: codeflow_core::hooks::PolicyLevel,
    range_check: bool,
) -> Violation {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("ci-fixture");
    // No script: the binary is not there, so the check cannot start.
    if let Some(script) = script {
        std::fs::write(&exe, script).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let policy = GitPolicy {
        test_gate_on_push: gate,
        ..Default::default()
    };
    let level = gate.to_string();
    let args: Vec<&str> = if range_check {
        vec!["ci", "--run-level", &level, "--into=main"]
    } else {
        vec!["ci", "--into=main"]
    };
    let mut report = StageReport::default();
    run_check_with(
        &exe,
        dir.path(),
        &args,
        None,
        &policy,
        &mut report,
        &mut Vec::new(),
    );
    assert_eq!(report.violations.len(), 1, "{report:?}");
    report.violations.remove(0)
}

/// A range check that gives no verdict stops the push at every push gate
/// level: another exit code, a signal, or no start at all.
#[cfg(unix)]
#[test]
fn a_range_check_without_a_verdict_stops_the_push_at_every_gate() {
    use codeflow_core::hooks::PolicyLevel;
    let cases = [
        (Some("#!/bin/sh\nexit 3\n"), "exit code 3"),
        (Some("#!/bin/sh\nkill -9 $$\n"), "a signal ended the check"),
        (None, "could not start"),
    ];
    for gate in [PolicyLevel::Warn, PolicyLevel::Off, PolicyLevel::Allow] {
        let tail = format!("so the push stops although git.test_gate_on_push is {gate}");
        for (script, reason) in cases {
            let failed = unfinished_check(script, gate, true);
            assert_eq!(failed.level, PolicyLevel::Block, "{gate} {reason}");
            assert!(
                failed.message.contains(reason) && failed.message.contains(&tail),
                "{gate} {reason}: {}",
                failed.message
            );
        }
    }
}

/// A check run without the push gate's level keeps that level when it
/// gives no verdict; only a range check stops the push. (The release
/// preflight has its own runner and keeps the gate's level too.)
#[cfg(unix)]
#[test]
fn a_check_without_a_run_level_keeps_the_gate_level() {
    use codeflow_core::hooks::PolicyLevel;
    for gate in [PolicyLevel::Warn, PolicyLevel::Off] {
        for script in [Some("#!/bin/sh\nexit 3\n"), None] {
            let failed = unfinished_check(script, gate, false);
            assert_eq!(failed.level, gate, "{failed:?}");
            assert!(
                !failed.message.contains("so the push stops"),
                "{}",
                failed.message
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn round_two_unavailable_destination_refuses_before_ci() {
    use std::os::unix::fs::PermissionsExt;
    let h = History::new();
    let base = h.git(&["rev-parse", "HEAD"]);
    h.task("main");
    let branch = "task/TSK-001-work";
    let pushed = PushRef {
        local_ref: format!("refs/heads/{branch}"),
        local_sha: h.git(&["rev-parse", "HEAD"]),
        remote_ref: format!("refs/heads/{branch}"),
        remote_sha: base,
    };
    let listing = OnceCell::from(Err("fixture: destination unavailable".into()));
    let advertised = OnceCell::new();
    let answer = OnceCell::new();
    let anchor = OnceCell::new();
    let fetch_failed = OnceCell::new();
    let destination = Destination {
        limits: codeflow_core::git::remote_query::QueryLimits::default(),
        listing: &listing,
        answer: &answer,
        anchor: &anchor,
        fetch_failed: &fetch_failed,
        fork: None,
        url: None,
        advertised: &advertised,
        namespace: None,
        tracking: None,
        policy: &GitPolicy::default(),
    };
    let exe = h.local.path().join("ci-fixture");
    std::fs::write(&exe, "#!/bin/sh\nprintf '%s\\n' \"$@\" > arguments.txt\n").unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut report = StageReport::default();
    let result = run_ci_ranges(
        &exe,
        h.local.path(),
        &[&pushed],
        &destination,
        &mut report,
        &mut Vec::new(),
    );
    // TSK-1077: an unasked destination is no authority and no
    // initialization; the push is refused, as an error or a violation.
    let said: Vec<String> = result
        .err()
        .into_iter()
        .chain(report.violations.iter().map(|v| v.message.clone()))
        .collect();
    assert!(
        said.iter()
            .any(|text| text.contains("destination unavailable")),
        "{said:#?}"
    );
    assert!(!h.local.path().join("arguments.txt").exists());
}

/// Default branch names a destination can advertise and how the hook
/// shows them (TSK-388): an OSC title sequence, which only a server that is
/// not git sends, the C1 control CSI (U+009B), which git accepts in a
/// branch name, and an ordinary name, shown unchanged.
const DEFAULTS: [(&str, &str); 5] = [
    ("ev\u{1b}]0;owned\u{7}il", "ev\\x1b]0;owned\\x07il"),
    ("ev\u{9b}31mil", "ev\\x9b31mil"),
    ("ev\u{2028}il", "ev\\u{2028}il"),
    ("ev\u{202e}lim", "ev\\u{202e}lim"),
    ("trunk", "trunk"),
];

/// Whether `text` holds a control character other than a line break, or
/// a line separator or right-to-left override.
fn controls(text: &str) -> bool {
    text.chars()
        .any(|c| (c.is_control() && c != '\n') || matches!(c, '\u{2028}' | '\u{202e}'))
}

#[test]
fn a_declared_target_falls_back_to_the_default_branch_named_escaped() {
    for (name, shown) in &DEFAULTS[1..] {
        let h = History::new();
        let base = h.git(&["rev-parse", "main"]);
        h.advertise("main", name);
        command(
            h.remote.path(),
            &["symbolic-ref", "HEAD", &format!("refs/heads/{name}")],
        );
        h.git(&["checkout", "-q", "-b", "task/TSK-001-change"]);
        h.task("master");
        let hidden = h.commit("earlier", "earlier", "fix: earlier work");
        h.advertise(&hidden, "master");
        let head = h.commit("later", "later", "fix: later work");
        let range = h.range("task/TSK-001-change", &head, NEW);
        assert_eq!(range.base, base);
        for expected in [
            format!("using the destination's default target '{shown}'"),
            format!("uses advertised target '{shown}'"),
        ] {
            assert!(
                range.notices.iter().any(|text| text.contains(&expected)),
                "{expected}: {:?}",
                range.notices
            );
        }
        assert!(
            !range.notices.iter().any(|text| controls(text)),
            "{:?}",
            range.notices
        );
    }
}

/// What the hook prints when it judges `pushed` against a destination
/// whose default branch is `name` at `tip`: its status lines, violation
/// messages, step names (the commands it shows) and any error. A fixture
/// stands in for `codeflow ci` and writes its arguments to
/// `arguments.txt`.
#[cfg(unix)]
fn judged_against(h: &History, name: &str, tip: &str, pushed: &[PushRef]) -> Vec<String> {
    use std::os::unix::fs::PermissionsExt;
    let oid = git2::Oid::from_str(tip).unwrap();
    let listing = OnceCell::from(Ok(format!(
        "ref: refs/heads/{name}\tHEAD\n{tip}\tHEAD\n{tip}\trefs/heads/{name}\n"
    )));
    let answer = OnceCell::from(Ok(release_line::Destination {
        url: h.remote.path().to_str().map(str::to_string),
        default: Some((name.to_string(), oid)),
        heads: vec![(name.to_string(), oid)],
        limits: codeflow_core::git::remote_query::QueryLimits::default(),
        auth: None,
    }));
    let advertised = OnceCell::new();
    let anchor = OnceCell::new();
    let fetch_failed = OnceCell::new();
    let destination = Destination {
        limits: codeflow_core::git::remote_query::QueryLimits::default(),
        listing: &listing,
        answer: &answer,
        anchor: &anchor,
        fetch_failed: &fetch_failed,
        fork: None,
        url: h.remote.path().to_str(),
        advertised: &advertised,
        namespace: None,
        tracking: None,
        policy: &GitPolicy::default(),
    };
    let exe = h.local.path().join("ci-fixture");
    std::fs::write(&exe, "#!/bin/sh\nprintf '%s\\n' \"$@\" > arguments.txt\n").unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut report = StageReport::default();
    let mut steps = Vec::new();
    let pushed: Vec<&PushRef> = pushed.iter().collect();
    let error = run_ci_ranges(
        &exe,
        h.local.path(),
        &pushed,
        &destination,
        &mut report,
        &mut steps,
    )
    .err();
    report
        .status
        .into_iter()
        .chain(report.violations.into_iter().map(|v| v.message))
        .chain(steps.into_iter().map(|step| step.name))
        .chain(error)
        .collect()
}

/// The hook names the destination's default branch escaped in its own
/// messages and in the `codeflow ci` command it shows, and hands the name
/// to `codeflow ci` unchanged.
#[cfg(unix)]
#[test]
fn the_destination_default_branch_is_named_escaped() {
    let valid = "{\"schema_version\": 1, \"git\": {}}\n";
    for (name, shown) in DEFAULTS {
        for (policy, expected) in [
            (
                Some(valid),
                vec![
                    format!("with the policy at {shown} "),
                    format!("everything it adds to {shown} at "),
                ],
            ),
            (Some("{\n"), vec![format!("the policy at {shown} ")]),
            (
                None,
                vec![format!("with the shipped defaults, since {shown} ")],
            ),
        ] {
            let h = History::new();
            if let Some(policy) = policy {
                h.commit(".codeflow/policy.json", policy, "chore: add the policy");
            }
            let tip = h.git(&["rev-parse", "HEAD"]);
            let mut pushed = Vec::new();
            for branch in ["integration/release-1", "feat/work"] {
                h.git(&["checkout", "-q", "-b", branch, &tip]);
                pushed.push(PushRef {
                    local_ref: format!("refs/heads/{branch}"),
                    local_sha: h.commit(branch, "work", "feat: work"),
                    remote_ref: format!("refs/heads/{branch}"),
                    remote_sha: NEW.to_string(),
                });
            }
            let printed = judged_against(&h, name, &tip, &pushed);
            for expected in &expected {
                assert!(
                    printed.iter().any(|text| text.contains(expected.as_str())),
                    "{expected}: {printed:#?}"
                );
            }
            assert!(!printed.iter().any(|text| controls(text)), "{printed:#?}");
            // A name with ESC is no branch name, so no check runs for it.
            if policy == Some(valid) && !name.contains('\u{1b}') {
                assert!(
                    printed
                        .iter()
                        .any(|text| text.contains(&format!("--into={shown}"))),
                    "{printed:#?}"
                );
                let handed = std::fs::read_to_string(h.local.path().join("arguments.txt")).unwrap();
                assert!(
                    handed.lines().any(|line| line == format!("--into={name}")),
                    "{handed}"
                );
            }
        }
    }
}

/// `run_ci_ranges` for `feat/work` against a destination that advertises
/// no branches, where `tracking` names the remote whose tracking refs this
/// clone may hold.
#[cfg(unix)]
fn judged_by_an_empty_destination(h: &History, tracking: Option<&str>) -> (Vec<String>, bool) {
    use std::os::unix::fs::PermissionsExt;
    let base = h.git(&["rev-parse", "HEAD"]);
    h.git(&["checkout", "-q", "-b", "feat/work", &base]);
    let pushed = [PushRef {
        local_ref: "refs/heads/feat/work".into(),
        local_sha: h.commit("work.txt", "work", "feat: work"),
        remote_ref: "refs/heads/feat/work".into(),
        remote_sha: NEW.to_string(),
    }];
    let listing = OnceCell::from(Ok(String::new()));
    let answer = OnceCell::from(Ok(release_line::Destination {
        url: h.remote.path().to_str().map(str::to_string),
        default: None,
        heads: Vec::new(),
        limits: codeflow_core::git::remote_query::QueryLimits::default(),
        auth: None,
    }));
    let (advertised, anchor, fetch_failed) = (OnceCell::new(), OnceCell::new(), OnceCell::new());
    let destination = Destination {
        limits: codeflow_core::git::remote_query::QueryLimits::default(),
        listing: &listing,
        answer: &answer,
        anchor: &anchor,
        fetch_failed: &fetch_failed,
        fork: None,
        url: h.remote.path().to_str(),
        advertised: &advertised,
        namespace: tracking.map(|_| "refs/remotes/origin/"),
        tracking,
        policy: &GitPolicy::default(),
    };
    let exe = h.local.path().join("ci-fixture");
    std::fs::write(&exe, "#!/bin/sh\nprintf '%s\\n' \"$@\" > arguments.txt\n").unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut report = StageReport::default();
    let mut steps = Vec::new();
    let pushed: Vec<&PushRef> = pushed.iter().collect();
    let error = run_ci_ranges(
        &exe,
        h.local.path(),
        &pushed,
        &destination,
        &mut report,
        &mut steps,
    )
    .err();
    let ran = h.local.path().join("arguments.txt").exists();
    let printed = report
        .status
        .into_iter()
        .chain(report.violations.into_iter().map(|v| v.message))
        .chain(error)
        .collect();
    (printed, ran)
}

/// TSK-1077 AC-4: a destination that advertises no branches while this
/// clone still holds its tracking refs left no authority, and pre-push ran
/// a best-effort `codeflow ci` with the working copy's policy from the
/// stale tracking refs. It now refuses with the fetch route.
#[cfg(unix)]
#[test]
fn stale_tracking_refs_for_an_empty_destination_refuse_with_the_fetch_route() {
    let h = History::new();
    let tip = h.git(&["rev-parse", "HEAD"]);
    h.git(&["update-ref", "refs/remotes/origin/main", &tip]);
    let (printed, ran) = judged_by_an_empty_destination(&h, Some("origin"));
    assert!(!ran, "no codeflow ci runs: {printed:#?}");
    assert!(
        printed
            .iter()
            .any(|text| text.contains("run git fetch --prune origin")),
        "{printed:#?}"
    );
    assert!(
        !printed.iter().any(|text| text.contains("best-effort")),
        "{printed:#?}"
    );
}

/// TSK-1077 AC-3 at pre-push: a destination that advertises no branches,
/// with no tracking refs for it here, is labelled initialization and no
/// check runs with a policy the push controls.
#[cfg(unix)]
#[test]
fn an_empty_destination_without_tracking_refs_is_initialization() {
    let h = History::new();
    let (printed, ran) = judged_by_an_empty_destination(&h, Some("origin"));
    assert!(!ran, "{printed:#?}");
    assert!(
        printed
            .iter()
            .any(|text| text.starts_with("initialization: ")),
        "{printed:#?}"
    );
}

/// Review round 01 F2: a stale tracking ref outside `refs/remotes/<remote>/`
/// still refuses, under an exact fetch mapping and under a later mapping
/// after a glob one. Before the fix only the first glob mapping was read,
/// and both pushes were labelled initialization.
#[cfg(unix)]
#[test]
fn stale_refs_under_any_fetch_mapping_refuse_with_the_fetch_route() {
    for (mappings, stale) in [
        (
            &["+refs/heads/main:refs/mirror/main"][..],
            "refs/mirror/main",
        ),
        (
            &[
                "+refs/heads/*:refs/remotes/origin/*",
                "+refs/heads/release:refs/archive/release",
            ][..],
            "refs/archive/release",
        ),
    ] {
        let h = History::new();
        h.git(&[
            "config",
            "--replace-all",
            "remote.origin.fetch",
            mappings[0],
        ]);
        for mapping in &mappings[1..] {
            h.git(&["config", "--add", "remote.origin.fetch", mapping]);
        }
        let tip = h.git(&["rev-parse", "HEAD"]);
        h.git(&["update-ref", stale, &tip]);
        let (printed, ran) = judged_by_an_empty_destination(&h, Some("origin"));
        assert!(!ran, "{stale}: {printed:#?}");
        assert!(
            printed
                .iter()
                .any(|text| text.contains(stale) && text.contains("run git fetch --prune origin")),
            "{stale}: {printed:#?}"
        );
    }
}

/// A check the hook runs can quote a name the destination supplied; the
/// hook relays its output with each control character escaped, and keeps
/// the rest, line breaks and tabs included, unchanged.
#[cfg(unix)]
#[test]
fn a_relayed_check_output_shows_control_characters_escaped() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("check-fixture");
    std::fs::write(
        &exe,
        "#!/bin/sh\nprintf \"codeflow ci: warning \\342\\200\\224 target 'ev\\033]0;owned\\007il\\342\\200\\256'\\n  sanctioned:\\tfix it\\n\" >&2\n",
    )
    .unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut report = StageReport::default();
    run_check_with(
        &exe,
        dir.path(),
        &["ci"],
        None,
        &GitPolicy::default(),
        &mut report,
        &mut Vec::new(),
    );
    assert_eq!(
        report.relayed,
        [
            "`codeflow ci`: codeflow ci: warning \u{2014} target 'ev\\x1b]0;owned\\x07il\\u{202e}'\n  sanctioned:\tfix it"
        ],
        "{report:?}"
    );
}

#[test]
fn push_set_main_based_epic_task_ignores_stale_integration_line_behind_main() {
    let h = History::new();
    let stale_line = h.git(&["rev-parse", "main"]);
    h.advertise(&stale_line, "integration/EPC-001-line");
    // Advance main well past the stale epic integration branch.
    h.commit("main-1.txt", "1", "feat: landed on main 1");
    let main_tip = h.commit("main-2.txt", "2", "feat: landed on main 2");
    h.advertise(&main_tip, "main");
    // Branch a task from current main whose record still names the stale epic line.
    h.git(&["checkout", "-q", "-b", "task/TSK-001-change", &main_tip]);
    h.task("integration/EPC-001-line");
    let head = h.commit("work.txt", "work", "feat: task work on main");

    let range = h.range("task/TSK-001-change", &head, NEW);
    assert_eq!(
        range.base, main_tip,
        "must select main, not stale epic line"
    );
    assert!(
        range
            .notices
            .iter()
            .any(|text| text.contains("behind destination default 'main'")),
        "{:?}",
        range.notices
    );
    assert!(
        range
            .notices
            .iter()
            .any(|text| text.contains("uses advertised target 'main'")),
        "{:?}",
        range.notices
    );

    // ci_target must also switch to the destination default so --base and --into agree.
    let pushed = PushRef {
        local_ref: "refs/heads/task/TSK-001-change".into(),
        local_sha: head,
        remote_ref: "refs/heads/task/TSK-001-change".into(),
        remote_sha: NEW.into(),
    };
    let judged = Judged::Target {
        target: "main".into(),
        tip: main_tip,
        policy: Box::default(),
        defaults: false,
    };
    let (listing, advertised, answer, anchor, fetch_failed) = (
        OnceCell::new(),
        OnceCell::new(),
        OnceCell::new(),
        OnceCell::new(),
        OnceCell::new(),
    );
    let destination = Destination {
        limits: codeflow_core::git::remote_query::QueryLimits::default(),
        listing: &listing,
        answer: &answer,
        anchor: &anchor,
        fetch_failed: &fetch_failed,
        fork: None,
        url: h.remote.path().to_str(),
        advertised: &advertised,
        namespace: None,
        tracking: None,
        policy: &GitPolicy::default(),
    };
    let mut report = StageReport::default();
    let target = ci_target(
        h.local.path(),
        &pushed,
        "task/TSK-001-change",
        &judged,
        &destination,
        &mut report,
    )
    .unwrap();
    assert_eq!(target.as_deref(), Some("main"), "{:?}", report.status);
    assert!(
        report
            .status
            .iter()
            .any(|text| text.contains("behind destination default 'main'")),
        "{:?}",
        report.status
    );
}

#[test]
fn push_set_active_diverged_epic_line_keeps_declared_target() {
    let h = History::new();
    let fork = h.git(&["rev-parse", "main"]);
    // An active diverged epic line has its own commits not yet in main.
    h.git(&["checkout", "-q", "-b", "integration/EPC-001-line", &fork]);
    let diverged_tip = h.commit("epic.txt", "epic", "feat: active epic commit");
    h.advertise(&diverged_tip, "integration/EPC-001-line");
    // Advance main past the fork point without merging the epic line.
    h.git(&["checkout", "-q", "main"]);
    h.commit("main-1.txt", "1", "feat: landed on main 1");
    let main_tip = h.commit("main-2.txt", "2", "feat: landed on main 2");
    h.advertise(&main_tip, "main");
    // Branch a task from current main whose record names the active diverged epic line.
    h.git(&["checkout", "-q", "-b", "task/TSK-001-change", &main_tip]);
    h.task("integration/EPC-001-line");
    let head = h.commit("work.txt", "work", "feat: task work");

    let range = h.range("task/TSK-001-change", &head, NEW);
    assert_eq!(
        range.base, fork,
        "active diverged epic line with unmerged commits must keep its declared target"
    );
    assert!(
        range
            .notices
            .iter()
            .any(|text| text.contains("uses advertised target 'integration/EPC-001-line'")),
        "{:?}",
        range.notices
    );

    let pushed = PushRef {
        local_ref: "refs/heads/task/TSK-001-change".into(),
        local_sha: head,
        remote_ref: "refs/heads/task/TSK-001-change".into(),
        remote_sha: NEW.into(),
    };
    let judged = Judged::Target {
        target: "main".into(),
        tip: main_tip,
        policy: Box::default(),
        defaults: false,
    };
    let (listing, advertised, answer, anchor, fetch_failed) = (
        OnceCell::new(),
        OnceCell::new(),
        OnceCell::new(),
        OnceCell::new(),
        OnceCell::new(),
    );
    let destination = Destination {
        limits: codeflow_core::git::remote_query::QueryLimits::default(),
        listing: &listing,
        answer: &answer,
        anchor: &anchor,
        fetch_failed: &fetch_failed,
        fork: None,
        url: h.remote.path().to_str(),
        advertised: &advertised,
        namespace: None,
        tracking: None,
        policy: &GitPolicy::default(),
    };
    let mut report = StageReport::default();
    let target = ci_target(
        h.local.path(),
        &pushed,
        "task/TSK-001-change",
        &judged,
        &destination,
        &mut report,
    )
    .unwrap();
    assert_eq!(
        target.as_deref(),
        Some("integration/EPC-001-line"),
        "{:?}",
        report.status
    );
}

#[test]
fn push_set_epic_task_based_on_current_integration_line_ahead_of_main_keeps_line() {
    for main_also_advances in [false, true] {
        let h = History::new();
        let fork = h.git(&["rev-parse", "main"]);
        h.git(&["checkout", "-q", "-b", "integration/EPC-001-line", &fork]);
        let line_tip = h.commit("line.txt", "line", "feat: epic line work");
        h.advertise(&line_tip, "integration/EPC-001-line");
        if main_also_advances {
            h.git(&["checkout", "-q", "main"]);
            let main_tip = h.commit("main-1.txt", "1", "feat: unrelated main commit");
            h.advertise(&main_tip, "main");
        }
        h.git(&["checkout", "-q", "-b", "task/TSK-001-change", &line_tip]);
        h.task("integration/EPC-001-line");
        let head = h.commit("task.txt", "task", "feat: task work on epic line");

        let range = h.range("task/TSK-001-change", &head, NEW);
        assert_eq!(
            range.base, line_tip,
            "main_also_advances={main_also_advances}"
        );
        assert!(
            range
                .notices
                .iter()
                .any(|text| text.contains("uses advertised target 'integration/EPC-001-line'")),
            "main_also_advances={main_also_advances}: {:?}",
            range.notices
        );

        let pushed = PushRef {
            local_ref: "refs/heads/task/TSK-001-change".into(),
            local_sha: head,
            remote_ref: "refs/heads/task/TSK-001-change".into(),
            remote_sha: NEW.into(),
        };
        let judged = Judged::Target {
            target: "main".into(),
            tip: h.git(&["rev-parse", "main"]),
            policy: Box::default(),
            defaults: false,
        };
        let (listing, advertised, answer, anchor, fetch_failed) = (
            OnceCell::new(),
            OnceCell::new(),
            OnceCell::new(),
            OnceCell::new(),
            OnceCell::new(),
        );
        let destination = Destination {
            limits: codeflow_core::git::remote_query::QueryLimits::default(),
            listing: &listing,
            answer: &answer,
            anchor: &anchor,
            fetch_failed: &fetch_failed,
            fork: None,
            url: h.remote.path().to_str(),
            advertised: &advertised,
            namespace: None,
            tracking: None,
            policy: &GitPolicy::default(),
        };
        let mut report = StageReport::default();
        let target = ci_target(
            h.local.path(),
            &pushed,
            "task/TSK-001-change",
            &judged,
            &destination,
            &mut report,
        )
        .unwrap();
        assert_eq!(
            target.as_deref(),
            Some("integration/EPC-001-line"),
            "main_also_advances={main_also_advances}: {:?}",
            report.status
        );
    }
}

#[test]
fn push_set_stacked_main_based_chain_ignores_stale_integration_line() {
    for advertise_predecessor in [false, true] {
        let h = History::new();
        let stale_line = h.git(&["rev-parse", "main"]);
        h.advertise(&stale_line, "integration/EPC-001-line");
        h.commit("main-1.txt", "1", "feat: landed on main 1");
        let main_tip = h.commit("main-2.txt", "2", "feat: landed on main 2");
        h.advertise(&main_tip, "main");
        // Stack task/TSK-001-change on top of an unlanded main-based predecessor.
        h.git(&[
            "checkout",
            "-q",
            "-b",
            "task/TSK-003-predecessor",
            &main_tip,
        ]);
        let pred_tip = h.commit("pred.txt", "pred", "feat: predecessor work");
        if advertise_predecessor {
            h.advertise(&pred_tip, "task/TSK-003-predecessor");
        }
        h.git(&["checkout", "-q", "-b", "task/TSK-001-change", &pred_tip]);
        h.task("integration/EPC-001-line");
        let head = h.commit("succ.txt", "succ", "feat: successor work");

        let range = h.range("task/TSK-001-change", &head, NEW);
        assert_eq!(
            range.base, main_tip,
            "advertise_predecessor={advertise_predecessor}"
        );
        // Both stacked commits are in the checked range, and nothing from stale_line..main_tip is.
        let checked = h.git(&["rev-list", &format!("{}..{head}", range.base)]);
        assert!(checked.lines().any(|sha| sha == pred_tip), "{checked}");
        assert!(checked.lines().any(|sha| sha == head), "{checked}");
        assert!(!checked.lines().any(|sha| sha == stale_line), "{checked}");
        assert!(
            range
                .notices
                .iter()
                .any(|text| text.contains("uses advertised target 'main'")),
            "{:?}",
            range.notices
        );
    }
}

#[cfg(unix)]
#[test]
fn push_set_run_ci_ranges_passes_main_base_and_into_when_epic_line_is_stale() {
    use std::os::unix::fs::PermissionsExt;
    let h = History::new();
    let stale_line = h.git(&["rev-parse", "main"]);
    h.advertise(&stale_line, "integration/EPC-001-line");
    let main_tip = h.commit("main-1.txt", "1", "feat: landed on main");
    h.advertise(&main_tip, "main");
    h.git(&["checkout", "-q", "-b", "task/TSK-001-change", &main_tip]);
    h.task("integration/EPC-001-line");
    let head = h.commit("work.txt", "work", "feat: task work on main");

    let exe = h.local.path().join("ci-fixture");
    std::fs::write(&exe, "#!/bin/sh\nprintf '%s\\n' \"$@\" > arguments.txt\n").unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();

    let (listing, advertised, answer, anchor, fetch_failed) = (
        OnceCell::new(),
        OnceCell::new(),
        OnceCell::new(),
        OnceCell::new(),
        OnceCell::new(),
    );
    let destination = Destination {
        limits: codeflow_core::git::remote_query::QueryLimits::default(),
        listing: &listing,
        answer: &answer,
        anchor: &anchor,
        fetch_failed: &fetch_failed,
        fork: None,
        url: h.remote.path().to_str(),
        advertised: &advertised,
        namespace: None,
        tracking: None,
        policy: &GitPolicy::default(),
    };
    let pushed = PushRef {
        local_ref: "refs/heads/task/TSK-001-change".into(),
        local_sha: head,
        remote_ref: "refs/heads/task/TSK-001-change".into(),
        remote_sha: NEW.into(),
    };
    let mut report = StageReport::default();
    let mut steps = Vec::new();
    run_ci_ranges(
        &exe,
        h.local.path(),
        &[&pushed],
        &destination,
        &mut report,
        &mut steps,
    )
    .unwrap();

    let args: Vec<String> = std::fs::read_to_string(h.local.path().join("arguments.txt"))
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect();
    let arg_value = |flag: &str| {
        args.windows(2)
            .find(|pair| pair[0] == flag)
            .map(|pair| pair[1].as_str())
    };
    assert_eq!(arg_value("--base"), Some(main_tip.as_str()), "{args:?}");
    assert_eq!(
        arg_value("--policy-from"),
        Some(main_tip.as_str()),
        "{args:?}"
    );
    assert_eq!(
        arg_value("--commits-from"),
        Some(main_tip.as_str()),
        "{args:?}"
    );
    assert!(args.iter().any(|arg| arg == "--into=main"), "{args:?}");
}

#[test]
fn push_set_bounded_by_prefers_default_tip_over_advertised_predecessor() {
    let h = History::new();
    let stale_line = h.git(&["rev-parse", "main"]);
    h.advertise(&stale_line, "integration/EPC-001-line");
    h.commit("main-1.txt", "1", "feat: landed on main 1");
    let main_tip = h.commit("main-2.txt", "2", "feat: landed on main 2");
    h.advertise(&main_tip, "main");
    // Advertise a predecessor branch descended from main.
    h.git(&[
        "checkout",
        "-q",
        "-b",
        "task/TSK-003-predecessor",
        &main_tip,
    ]);
    let pred_tip = h.commit("pred.txt", "pred", "feat: predecessor work");
    h.advertise(&pred_tip, "task/TSK-003-predecessor");
    // Stack the task on top of the advertised predecessor.
    h.git(&["checkout", "-q", "-b", "task/TSK-001-change", &pred_tip]);
    h.task("integration/EPC-001-line");
    let head = h.commit("succ.txt", "succ", "feat: successor work");

    let pushed = PushRef {
        local_ref: "refs/heads/task/TSK-001-change".into(),
        local_sha: head.clone(),
        remote_ref: "refs/heads/task/TSK-001-change".into(),
        remote_sha: NEW.into(),
    };
    let (listing, advertised, answer, anchor, fetch_failed) = (
        OnceCell::new(),
        OnceCell::new(),
        OnceCell::new(),
        OnceCell::new(),
        OnceCell::new(),
    );
    let destination = Destination {
        limits: codeflow_core::git::remote_query::QueryLimits::default(),
        listing: &listing,
        answer: &answer,
        anchor: &anchor,
        fetch_failed: &fetch_failed,
        fork: None,
        url: h.remote.path().to_str(),
        advertised: &advertised,
        namespace: None,
        tracking: None,
        policy: &GitPolicy::default(),
    };

    // own_line_tip preserves the destination default tip when superseding a stale line.
    let line = own_line_tip(h.local.path(), &pushed, &destination).unwrap();
    assert_eq!(line.as_deref(), Some(main_tip.as_str()));

    // bounded_by selects main_tip even when pred_tip (descended from main) hides main_tip
    // from rev-list --boundary.
    let known = [stale_line, main_tip.clone(), pred_tip];
    let selected = bounded_by(h.local.path(), &head, known.iter(), None, line.as_deref()).unwrap();
    assert_eq!(selected.as_deref(), Some(main_tip.as_str()));
}

#[test]
fn push_set_bounded_by_prefers_line_merge_base_over_older_on_line_boundary() {
    let h = History::new();
    let stale_line = h.git(&["rev-parse", "main"]);
    h.advertise(&stale_line, "integration/EPC-001-line");
    let old_main = h.commit("main-1.txt", "1", "feat: landed on main 1");
    let main_tip = h.commit("main-2.txt", "2", "feat: landed on main 2");
    h.advertise(&main_tip, "main");
    // Unadvertised side branch from an older ancestor of main.
    h.git(&["checkout", "-q", "-b", "side/older-main", &old_main]);
    let side_tip = h.commit("side.txt", "side", "feat: side work from older main");
    // Advertised predecessor descended from main_tip (hides main_tip from rev-list --boundary).
    h.git(&[
        "checkout",
        "-q",
        "-b",
        "task/TSK-003-predecessor",
        &main_tip,
    ]);
    let pred_tip = h.commit("pred.txt", "pred", "feat: predecessor work");
    h.advertise(&pred_tip, "task/TSK-003-predecessor");
    // Task branch stacked on pred_tip merges side_tip, so rev-list --boundary reports both
    // pred_tip (off main) and old_main (a strictly older ancestor of main).
    h.git(&["checkout", "-q", "-b", "task/TSK-001-change", &pred_tip]);
    h.task("integration/EPC-001-line");
    h.commit("succ.txt", "succ", "feat: successor work");
    h.git(&[
        "merge",
        "-q",
        "--no-ff",
        "-m",
        "merge: include side branch",
        &side_tip,
    ]);
    let head = h.git(&["rev-parse", "HEAD"]);

    // Confirm the multi-boundary topology: pred_tip hides main_tip while the second merge
    // parent exposes old_main.
    let known = [stale_line, main_tip.clone(), pred_tip.clone()];
    let mut rev_input = format!("{head}\n");
    for sha in &known {
        let _ = writeln!(rev_input, "^{sha}");
    }
    let listed = git_input(
        h.local.path(),
        &["rev-list", "--boundary", "--stdin"],
        &rev_input,
    )
    .unwrap()
    .unwrap();
    let bounds: Vec<&str> = listed
        .split_terminator('\n')
        .filter_map(|l| l.strip_prefix('-'))
        .collect();
    assert!(bounds.contains(&pred_tip.as_str()), "bounds: {bounds:?}");
    assert!(bounds.contains(&old_main.as_str()), "bounds: {bounds:?}");
    assert!(!bounds.contains(&main_tip.as_str()), "bounds: {bounds:?}");

    // bounded_by must select main_tip (merge-base with the preferred line), never old_main.
    let selected = bounded_by(
        h.local.path(),
        &head,
        known.iter(),
        None,
        Some(main_tip.as_str()),
    )
    .unwrap();
    assert_eq!(selected.as_deref(), Some(main_tip.as_str()));
}

/// Helper to build a `Destination` pointing at `h.remote` and compute `ci_target`.
fn resolve_ci_target_for_history(
    h: &History,
    branch: &str,
    head: &str,
    main_tip: &str,
) -> Result<(Option<String>, Vec<String>), String> {
    let pushed = PushRef {
        local_ref: format!("refs/heads/{branch}"),
        local_sha: head.to_string(),
        remote_ref: format!("refs/heads/{branch}"),
        remote_sha: NEW.into(),
    };
    let judged = Judged::Target {
        target: "main".into(),
        tip: main_tip.to_string(),
        policy: Box::default(),
        defaults: false,
    };
    let (listing, advertised, answer, anchor, fetch_failed) = (
        OnceCell::new(),
        OnceCell::new(),
        OnceCell::new(),
        OnceCell::new(),
        OnceCell::new(),
    );
    let destination = Destination {
        limits: codeflow_core::git::remote_query::QueryLimits::default(),
        listing: &listing,
        answer: &answer,
        anchor: &anchor,
        fetch_failed: &fetch_failed,
        fork: None,
        url: h.remote.path().to_str(),
        advertised: &advertised,
        namespace: None,
        tracking: None,
        policy: &GitPolicy::default(),
    };
    let mut report = StageReport::default();
    let target = ci_target(
        h.local.path(),
        &pushed,
        branch,
        &judged,
        &destination,
        &mut report,
    )?;
    Ok((target, report.status))
}

/// Helper to call `range_base` directly so negative tests can assert `Err`.
fn try_range_for_history(
    h: &History,
    branch: &str,
    head: &str,
) -> Result<(Option<String>, Vec<String>), String> {
    let pushed = PushRef {
        local_ref: format!("refs/heads/{branch}"),
        local_sha: head.to_string(),
        remote_ref: format!("refs/heads/{branch}"),
        remote_sha: NEW.into(),
    };
    let (listing, advertised, answer, anchor, fetch_failed) = (
        OnceCell::new(),
        OnceCell::new(),
        OnceCell::new(),
        OnceCell::new(),
        OnceCell::new(),
    );
    let destination = Destination {
        limits: codeflow_core::git::remote_query::QueryLimits::default(),
        listing: &listing,
        answer: &answer,
        anchor: &anchor,
        fetch_failed: &fetch_failed,
        fork: None,
        url: h.remote.path().to_str(),
        advertised: &advertised,
        namespace: None,
        tracking: None,
        policy: &GitPolicy::default(),
    };
    let mut notices = Vec::new();
    let range = range_base(h.local.path(), &pushed, &destination, &mut notices)?;
    Ok((range.map(|rb| rb.base), notices))
}

/// WQ-1284 Scenario A (Infra EPC-002): records-only `plan/EPC-002-*` targeting
/// `main` alongside a diverged `integration/EPC-002-*` line on origin must
/// select `main` (never auto-bind to the diverged epic line), both when
/// `origin/main` is current and when local `origin/main` is stale relative to
/// the remote's advertised `main`.
#[test]
fn push_set_planning_epc002_records_only_on_main_overrides_diverged_epic_line() {
    for stale_local_origin_main in [false, true] {
        let h = History::new();
        let line = "integration/EPC-002-infra";
        h.commit(
            "project-management/epics/EPC-002.md",
            "---\nid: EPC-002\ntitle: Infra\nstatus: active\nwork_type: feat\nspecs: []\ncreated: 2026-10-06\n---\n\n# Infra\n",
            "docs: plan EPC-002",
        );
        let fork = h.commit(
            "project-management/tasks/TSK-010.md",
            &format!("---\nid: TSK-010\nepic_id: EPC-002\ntitle: Line work\nstatus: todo\nwork_type: feat\nspecs: []\ndepends_on: []\nintegration_target: {line}\ncreated: 2026-10-06\n---\n\n# Line work\n"),
            "docs: plan TSK-010 on EPC-002 line",
        );
        h.advertise(&fork, "main");
        // Diverged integration/EPC-002-* line on origin with unmerged commits.
        h.git(&["checkout", "-q", "-b", line, &fork]);
        let diverged_tip = h.commit(
            "infra.txt",
            "diverged infra work",
            "feat: diverged EPC-002 commit",
        );
        h.advertise(&diverged_tip, line);
        h.git(&[
            "update-ref",
            &format!("refs/remotes/origin/{line}"),
            &diverged_tip,
        ]);
        // Advance main past the fork point without merging the diverged line.
        h.git(&["checkout", "-q", "main"]);
        h.commit("main-1.txt", "1", "feat: main advance 1");
        let main_tip = h.commit("main-2.txt", "2", "feat: main advance 2");
        h.advertise(&main_tip, "main");
        let origin_main_ref = if stale_local_origin_main {
            fork.as_str()
        } else {
            main_tip.as_str()
        };
        h.git(&["update-ref", "refs/remotes/origin/main", origin_main_ref]);

        // Records-only plan/EPC-002-* branched from current main.
        let branch = "plan/EPC-002-followup";
        h.git(&["checkout", "-q", "-b", branch, &main_tip]);
        let head = h.commit(
            "docs/plan/epc-002-followup.md",
            "# EPC-002 follow-up plan\n",
            "docs(plan): add EPC-002 follow-up plan",
        );

        let range = h.range(branch, &head, NEW);
        assert_eq!(
            range.base, main_tip,
            "stale_local_origin_main={stale_local_origin_main}: must bound against main, not diverged fork; notices={:?}",
            range.notices
        );
        assert!(
            range
                .notices
                .iter()
                .any(|text| text.contains("uses advertised target 'main'")),
            "stale_local_origin_main={stale_local_origin_main}: {:?}",
            range.notices
        );
        if stale_local_origin_main {
            assert!(
                range.notices.iter().any(|text| text.contains(
                    "planning branch 'plan/EPC-002-followup' targets destination default 'main' instead of diverged 'integration/EPC-002-infra'"
                )),
                "expected planning-branch notice in range.notices: {:?}",
                range.notices
            );
        }
        let (target, status) = resolve_ci_target_for_history(&h, branch, &head, &main_tip).unwrap();
        assert_eq!(
            target.as_deref(),
            Some("main"),
            "stale_local_origin_main={stale_local_origin_main}: status={status:?}"
        );
        if stale_local_origin_main {
            assert!(
                status.iter().any(|text| text.contains(
                    "planning branch 'plan/EPC-002-followup' targets destination default 'main' instead of diverged 'integration/EPC-002-infra'"
                )),
                "expected planning-branch notice in ci_target status: {status:?}"
            );
        }
    }
}

/// WQ-1284 Scenario B (Platform EPC-023): records-only `plan/EPC-023-*` whose
/// task record sets `integration_target: "main"` and `epic_id: EPC-023`
/// alongside a competing diverged `integration/EPC-023-*` line on origin must
/// select `main` even when `main` has or has not advanced past the fork point.
#[test]
fn push_set_planning_epc023_explicit_main_task_record_overrides_diverged_epic_line() {
    for main_advances in [true, false] {
        let h = History::new();
        let line = "integration/EPC-023-platform";
        h.commit(
            "project-management/epics/EPC-023.md",
            "---\nid: EPC-023\ntitle: Platform\nstatus: active\nwork_type: feat\nspecs: []\ncreated: 2026-10-06\n---\n\n# Platform\n",
            "docs: plan EPC-023",
        );
        let fork = h.commit(
            "project-management/tasks/TSK-020.md",
            &format!("---\nid: TSK-020\nepic_id: EPC-023\ntitle: Line work\nstatus: todo\nwork_type: feat\nspecs: []\ndepends_on: []\nintegration_target: {line}\ncreated: 2026-10-06\n---\n\n# Line work\n"),
            "docs: plan TSK-020 on EPC-023 line",
        );
        h.git(&["checkout", "-q", "-b", line, &fork]);
        let diverged_tip = h.commit(
            "platform.txt",
            "diverged platform work",
            "feat: diverged EPC-023 commit",
        );
        h.advertise(&diverged_tip, line);
        h.git(&[
            "update-ref",
            &format!("refs/remotes/origin/{line}"),
            &diverged_tip,
        ]);

        h.git(&["checkout", "-q", "main"]);
        let main_tip = if main_advances {
            h.commit("main-advance.txt", "advance", "feat: advance main")
        } else {
            fork.clone()
        };
        h.advertise(&main_tip, "main");
        h.git(&["update-ref", "refs/remotes/origin/main", &main_tip]);

        let branch = "plan/EPC-023-main-task";
        h.git(&["checkout", "-q", "-b", branch, &main_tip]);
        let head = h.commit(
            "project-management/tasks/TSK-021.md",
            "---\nid: TSK-021\nepic_id: EPC-023\ntitle: Main-targeted platform task\nstatus: todo\nwork_type: feat\nspecs: []\ndepends_on: []\nintegration_target: \"main\"\ncreated: 2026-10-06\n---\n\n# Main-targeted platform task\n",
            "docs(plan): add TSK-021 targeting main",
        );

        let range = h.range(branch, &head, NEW);
        assert_eq!(
            range.base, main_tip,
            "main_advances={main_advances}: notices={:?}",
            range.notices
        );
        assert!(
            range
                .notices
                .iter()
                .any(|text| text.contains("uses advertised target 'main'")),
            "main_advances={main_advances}: {:?}",
            range.notices
        );
        let (target, status) = resolve_ci_target_for_history(&h, branch, &head, &main_tip).unwrap();
        assert_eq!(
            target.as_deref(),
            Some("main"),
            "main_advances={main_advances}: status={status:?}"
        );
    }
}

fn diverged_epc023_history() -> (History, &'static str, String, String) {
    let h = History::new();
    let line = "integration/EPC-023-platform";
    h.commit(
        "project-management/epics/EPC-023.md",
        "---\nid: EPC-023\ntitle: Platform\nstatus: active\nwork_type: feat\nspecs: []\ncreated: 2026-10-06\n---\n\n# Platform\n",
        "docs: plan EPC-023",
    );
    let fork = h.commit(
        "project-management/tasks/TSK-020.md",
        &format!("---\nid: TSK-020\nepic_id: EPC-023\ntitle: Line work\nstatus: todo\nwork_type: feat\nspecs: []\ndepends_on: []\nintegration_target: {line}\ncreated: 2026-10-06\n---\n\n# Line work\n"),
        "docs: plan TSK-020 on EPC-023 line",
    );
    h.git(&["checkout", "-q", "-b", line, &fork]);
    let diverged_tip = h.commit("platform.txt", "diverged", "feat: diverged commit");
    h.advertise(&diverged_tip, line);
    h.git(&[
        "update-ref",
        &format!("refs/remotes/origin/{line}"),
        &diverged_tip,
    ]);
    h.git(&["checkout", "-q", "main"]);
    let main_tip = h.commit("main-1.txt", "1", "feat: main advance");
    h.advertise(&main_tip, "main");
    h.git(&["update-ref", "refs/remotes/origin/main", &main_tip]);
    (h, line, fork, main_tip)
}

/// WQ-1284 Negative tests: ambiguous planning targets and mismatched non-main
/// targets fail closed, while a planning branch explicitly targeting its
/// diverged epic line or carrying product code does not silently redirect to
/// `main`.
#[test]
fn push_set_planning_ambiguous_or_non_main_target_fails_closed() {
    // 1. Ambiguous: conflicting task targets (main vs integration/EPC-023-platform) fail closed.
    {
        let (h, line, _fork, main_tip) = diverged_epc023_history();
        let branch = "plan/EPC-023-ambiguous";
        h.git(&["checkout", "-q", "-b", branch, &main_tip]);
        h.commit(
            "project-management/tasks/TSK-021.md",
            "---\nid: TSK-021\nepic_id: EPC-023\ntitle: Main task\nstatus: todo\nwork_type: feat\nspecs: []\ndepends_on: []\nintegration_target: main\ncreated: 2026-10-06\n---\n\n# Main task\n",
            "docs(plan): add main task",
        );
        let head = h.commit(
            "project-management/tasks/TSK-022.md",
            &format!("---\nid: TSK-022\nepic_id: EPC-023\ntitle: Line task\nstatus: todo\nwork_type: feat\nspecs: []\ndepends_on: []\nintegration_target: {line}\ncreated: 2026-10-06\n---\n\n# Line task\n"),
            "docs(plan): add line task",
        );
        let range_err = try_range_for_history(&h, branch, &head).unwrap_err();
        assert!(
            range_err.contains("conflicting targets"),
            "expected conflicting targets error, got: {range_err}"
        );
        let target_err = resolve_ci_target_for_history(&h, branch, &head, &main_tip).unwrap_err();
        assert!(
            target_err.contains("conflicting targets"),
            "expected conflicting targets error, got: {target_err}"
        );
    }

    // 2. Non-main mismatched target fails closed.
    {
        let (h, _line, _fork, main_tip) = diverged_epc023_history();
        let branch = "plan/EPC-023-wrong-target";
        h.git(&["checkout", "-q", "-b", branch, &main_tip]);
        let head = h.commit(
            "project-management/tasks/TSK-023.md",
            "---\nid: TSK-023\nepic_id: EPC-023\ntitle: Other target\nstatus: todo\nwork_type: feat\nspecs: []\ndepends_on: []\nintegration_target: release/v1\ncreated: 2026-10-06\n---\n\n# Other target\n",
            "docs(plan): add task targeting release/v1",
        );
        let range_err = try_range_for_history(&h, branch, &head).unwrap_err();
        assert!(
            range_err.contains("non-default target 'release/v1'"),
            "expected non-default target error, got: {range_err}"
        );
        let target_err = resolve_ci_target_for_history(&h, branch, &head, &main_tip).unwrap_err();
        assert!(
            target_err.contains("non-default target 'release/v1'"),
            "expected non-default target error, got: {target_err}"
        );
    }

    // 3. Explicit non-main epic-line target keeps the diverged epic line (never redirects to main).
    {
        let (h, line, fork, main_tip) = diverged_epc023_history();
        let branch = "plan/EPC-023-line-task";
        h.git(&["checkout", "-q", "-b", branch, &main_tip]);
        let head = h.commit(
            "project-management/tasks/TSK-024.md",
            &format!("---\nid: TSK-024\nepic_id: EPC-023\ntitle: Epic line task\nstatus: todo\nwork_type: feat\nspecs: []\ndepends_on: []\nintegration_target: {line}\ncreated: 2026-10-06\n---\n\n# Epic line task\n"),
            "docs(plan): add task targeting epic line",
        );
        let range = h.range(branch, &head, NEW);
        assert_eq!(range.base, fork, "{:?}", range.notices);
        let (target, status) = resolve_ci_target_for_history(&h, branch, &head, &main_tip).unwrap();
        assert_eq!(target.as_deref(), Some(line), "{status:?}");
    }

    // 4. Non-records change (touches product code) does not get main planning override.
    {
        let (h, line, fork, main_tip) = diverged_epc023_history();
        let branch = "plan/EPC-023-with-code";
        h.git(&["checkout", "-q", "-b", branch, &main_tip]);
        h.commit(
            "project-management/tasks/TSK-025.md",
            "---\nid: TSK-025\nepic_id: EPC-023\ntitle: Main task\nstatus: todo\nwork_type: feat\nspecs: []\ndepends_on: []\nintegration_target: main\ncreated: 2026-10-06\n---\n\n# Main task\n",
            "docs(plan): add task",
        );
        let head = h.commit(
            "src/lib.rs",
            "pub fn sneaky() {}\n",
            "feat: sneaky product code",
        );
        let range = h.range(branch, &head, NEW);
        assert_eq!(range.base, fork, "{:?}", range.notices);
        let (target, status) = resolve_ci_target_for_history(&h, branch, &head, &main_tip).unwrap();
        assert_eq!(target.as_deref(), Some(line), "{status:?}");
    }
}

/// WQ-1284 B1: a plan branch that merges a diverged epic line and then targets
/// `main` must fail closed in both `declared_target` and `default_supersedes_base`
/// because the line merge-base is neither an ancestor of nor equal to `default_base`.
#[test]
fn push_set_planning_merging_diverged_line_then_targeting_main_fails_closed() {
    for stale_local_origin_main in [false, true] {
        let h = History::new();
        let line = "integration/EPC-023-platform";
        h.commit(
            "project-management/epics/EPC-023.md",
            "---\nid: EPC-023\ntitle: Platform\nstatus: active\nwork_type: feat\nspecs: []\ncreated: 2026-10-06\n---\n\n# Platform\n",
            "docs: plan EPC-023",
        );
        let fork = h.commit(
            "project-management/tasks/TSK-020.md",
            &format!("---\nid: TSK-020\nepic_id: EPC-023\ntitle: Line work\nstatus: todo\nwork_type: feat\nspecs: []\ndepends_on: []\nintegration_target: {line}\ncreated: 2026-10-06\n---\n\n# Line work\n"),
            "docs: plan TSK-020 on EPC-023 line",
        );
        // Diverged line carries a records-only commit so main_tip..head remains records-only after merge.
        h.git(&["checkout", "-q", "-b", line, &fork]);
        let diverged_tip = h.commit(
            "docs/plan/diverged-line.md",
            "# Diverged line plan\n",
            "docs(plan): diverged line commit",
        );
        h.advertise(&diverged_tip, line);
        h.git(&[
            "update-ref",
            &format!("refs/remotes/origin/{line}"),
            &diverged_tip,
        ]);

        h.git(&["checkout", "-q", "main"]);
        let main_tip = h.commit("main-1.txt", "1", "feat: main advance");
        h.advertise(&main_tip, "main");
        let origin_main_ref = if stale_local_origin_main {
            fork.as_str()
        } else {
            main_tip.as_str()
        };
        h.git(&["update-ref", "refs/remotes/origin/main", origin_main_ref]);

        let branch = "plan/EPC-023-merged-line";
        h.git(&["checkout", "-q", "-b", branch, &main_tip]);
        h.git(&[
            "merge",
            "-q",
            "--no-ff",
            "-m",
            "merge: pull in diverged epic line",
            &diverged_tip,
        ]);
        let head = h.commit(
            "project-management/tasks/TSK-026.md",
            "---\nid: TSK-026\nepic_id: EPC-023\ntitle: Main task after merge\nstatus: todo\nwork_type: feat\nspecs: []\ndepends_on: []\nintegration_target: main\ncreated: 2026-10-06\n---\n\n# Main task after merge\n",
            "docs(plan): add TSK-026 targeting main",
        );

        let range_err = try_range_for_history(&h, branch, &head).unwrap_err();
        assert!(
            range_err.contains("outside 'main'"),
            "stale_local_origin_main={stale_local_origin_main}: expected fail-closed outside-main error, got: {range_err}"
        );
        let target_err = resolve_ci_target_for_history(&h, branch, &head, &main_tip).unwrap_err();
        assert!(
            target_err.contains("outside 'main'"),
            "stale_local_origin_main={stale_local_origin_main}: expected fail-closed outside-main error, got: {target_err}"
        );
    }
}

/// WQ-1284 B2: target inference reads only changed tasks belonging to the
/// branch's epic and ignores `parent_line` on the epic record.
#[test]
fn push_set_planning_scopes_targets_to_own_epic_and_ignores_parent_line() {
    // (a) Mixed-epic plan branch: a task from EPC-999 declaring `main` must not
    // cause `plan/EPC-023-*` (at fork, not ahead of main) to select `main`.
    {
        let h = History::new();
        let line = "integration/EPC-023-platform";
        h.commit(
            "project-management/epics/EPC-023.md",
            "---\nid: EPC-023\ntitle: Platform\nstatus: active\nwork_type: feat\nspecs: []\ncreated: 2026-10-06\n---\n\n# Platform\n",
            "docs: plan EPC-023",
        );
        let fork = h.commit(
            "project-management/tasks/TSK-020.md",
            &format!("---\nid: TSK-020\nepic_id: EPC-023\ntitle: Line work\nstatus: todo\nwork_type: feat\nspecs: []\ndepends_on: []\nintegration_target: {line}\ncreated: 2026-10-06\n---\n\n# Line work\n"),
            "docs: plan TSK-020 on EPC-023 line",
        );
        h.advertise(&fork, "main");
        h.git(&["update-ref", "refs/remotes/origin/main", &fork]);
        h.git(&["checkout", "-q", "-b", line, &fork]);
        let diverged_tip = h.commit("platform.txt", "diverged", "feat: diverged commit");
        h.advertise(&diverged_tip, line);
        h.git(&[
            "update-ref",
            &format!("refs/remotes/origin/{line}"),
            &diverged_tip,
        ]);

        let branch = "plan/EPC-023-mixed-epic";
        h.git(&["checkout", "-q", "-b", branch, &fork]);
        let head = h.commit(
            "project-management/tasks/TSK-099.md",
            "---\nid: TSK-099\nepic_id: EPC-999\ntitle: Unrelated epic task\nstatus: todo\nwork_type: feat\nspecs: []\ndepends_on: []\nintegration_target: main\ncreated: 2026-10-06\n---\n\n# Unrelated epic task\n",
            "docs(plan): add unrelated EPC-999 task",
        );
        let range = h.range(branch, &head, NEW);
        assert_eq!(range.base, fork, "{:?}", range.notices);
        let (target, status) = resolve_ci_target_for_history(&h, branch, &head, &fork).unwrap();
        assert_eq!(
            target.as_deref(),
            Some(line),
            "unrelated epic task must not select main: {status:?}"
        );
    }

    // (b) Epic with `parent_line: main` alongside tasks targeting `integration/EPC-023-*`
    // must not falsely fail as conflicting targets: `planning_branch_target_at_revision`
    // ignores `parent_line` and sees only `NonDefault("integration/EPC-023-platform")`,
    // and `range_base` succeeds without a conflicting-target hard failure.
    {
        use codeflow_core::workgraph::{planning_branch_target_at_revision, PlanningBranchTarget};
        let (h, line, _fork, main_tip) = diverged_epc023_history();
        let branch = "plan/EPC-023-parent-line";
        h.git(&["checkout", "-q", "-b", branch, &main_tip]);
        h.commit(
            "project-management/epics/EPC-023.md",
            "---\nid: EPC-023\ntitle: Platform\nstatus: active\nwork_type: feat\nspecs: []\nparent_line: main\ncreated: 2026-10-06\n---\n\n# Platform\n",
            "docs(plan): set parent_line main on EPC-023",
        );
        let head = h.commit(
            "project-management/tasks/TSK-027.md",
            &format!("---\nid: TSK-027\nepic_id: EPC-023\ntitle: Line task\nstatus: todo\nwork_type: feat\nspecs: []\ndepends_on: []\nintegration_target: {line}\ncreated: 2026-10-06\n---\n\n# Line task\n"),
            "docs(plan): add TSK-027 targeting epic line",
        );
        let classified =
            planning_branch_target_at_revision(h.local.path(), branch, &head, "main", &main_tip)
                .unwrap();
        assert_eq!(
            classified,
            PlanningBranchTarget::NonDefault(line.to_string()),
            "parent_line on epic must not produce Ambiguous or ExplicitDefault"
        );
        let (base, _notices) = try_range_for_history(&h, branch, &head)
            .expect("parent_line on epic must not cause a conflicting-targets hard failure");
        assert!(base.is_some());
    }
}

#[cfg(unix)]
#[test]
fn push_set_integration_line_pure_default_ff_supersedes_base_and_omits_baseline_from() {
    use std::os::unix::fs::PermissionsExt;

    let h = History::new();
    let stale_line = h.git(&["rev-parse", "main"]);
    h.advertise(&stale_line, "integration/EPC-057-sync");
    h.commit("main-1.txt", "1", "feat: landed on main 1");
    let main_tip = h.commit("main-2.txt", "2", "feat: landed on main 2");
    h.advertise(&main_tip, "main");
    h.git(&[
        "checkout",
        "-q",
        "-b",
        "integration/EPC-057-sync",
        &main_tip,
    ]);

    let exe = h.local.path().join("ci-fixture");
    std::fs::write(&exe, "#!/bin/sh\nprintf '%s\\n' \"$@\" > arguments.txt\n").unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();

    let (listing, advertised, answer, anchor, fetch_failed) = (
        OnceCell::new(),
        OnceCell::new(),
        OnceCell::new(),
        OnceCell::new(),
        OnceCell::new(),
    );
    let destination = Destination {
        limits: codeflow_core::git::remote_query::QueryLimits::default(),
        listing: &listing,
        answer: &answer,
        anchor: &anchor,
        fetch_failed: &fetch_failed,
        fork: None,
        url: h.remote.path().to_str(),
        advertised: &advertised,
        namespace: None,
        tracking: None,
        policy: &GitPolicy::default(),
    };
    let pushed = PushRef {
        local_ref: "refs/heads/integration/EPC-057-sync".into(),
        local_sha: main_tip.clone(),
        remote_ref: "refs/heads/integration/EPC-057-sync".into(),
        remote_sha: stale_line,
    };
    let mut report = StageReport::default();
    let mut steps = Vec::new();
    run_ci_ranges(
        &exe,
        h.local.path(),
        &[&pushed],
        &destination,
        &mut report,
        &mut steps,
    )
    .unwrap();

    let args: Vec<String> = std::fs::read_to_string(h.local.path().join("arguments.txt"))
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect();
    let arg_value = |flag: &str| {
        args.windows(2)
            .find(|pair| pair[0] == flag)
            .map(|pair| pair[1].as_str())
    };
    assert_eq!(arg_value("--base"), Some(main_tip.as_str()), "{args:?}");
    assert_eq!(arg_value("--head"), Some(main_tip.as_str()), "{args:?}");
    assert_eq!(arg_value("--baseline-from"), None, "{args:?}");
    assert!(
        !args.iter().any(|arg| arg.starts_with("--into=")),
        "{args:?}"
    );
}

#[test]
fn push_set_integration_line_unlanded_commit_on_top_of_default_checks_unlanded_range() {
    let h = History::new();
    let stale_line = h.git(&["rev-parse", "main"]);
    h.advertise(&stale_line, "integration/EPC-057-sync");
    h.commit("main-1.txt", "1", "feat: landed on main 1");
    let main_tip = h.commit("main-2.txt", "2", "feat: landed on main 2");
    h.advertise(&main_tip, "main");
    h.git(&[
        "checkout",
        "-q",
        "-b",
        "integration/EPC-057-sync",
        &main_tip,
    ]);
    let head = h.commit("unlanded.txt", "extra", "feat: unlanded on top of main");

    let (listing, advertised, answer, anchor, fetch_failed) = (
        OnceCell::new(),
        OnceCell::new(),
        OnceCell::new(),
        OnceCell::new(),
        OnceCell::new(),
    );
    let destination = Destination {
        limits: codeflow_core::git::remote_query::QueryLimits::default(),
        listing: &listing,
        answer: &answer,
        anchor: &anchor,
        fetch_failed: &fetch_failed,
        fork: None,
        url: h.remote.path().to_str(),
        advertised: &advertised,
        namespace: None,
        tracking: None,
        policy: &GitPolicy::default(),
    };
    let pushed = PushRef {
        local_ref: "refs/heads/integration/EPC-057-sync".into(),
        local_sha: head,
        remote_ref: "refs/heads/integration/EPC-057-sync".into(),
        remote_sha: stale_line,
    };
    let Advertised::Tips(tips) = destination.advertised(h.local.path()) else {
        panic!("expected advertised tips");
    };
    let mut notices = Vec::new();
    let selected = target_base(h.local.path(), &pushed, &destination, tips, &mut notices)
        .unwrap()
        .expect("expected target_base");
    assert_eq!(selected.base, main_tip);
}

#[test]
fn push_set_diverged_integration_line_keeps_existing_tip() {
    let h = History::new();
    let fork = h.git(&["rev-parse", "main"]);
    h.git(&[
        "checkout",
        "-q",
        "-b",
        "integration/EPC-057-diverged",
        &fork,
    ]);
    let diverged_old = h.commit("line-only.txt", "line", "feat: line commit");
    h.advertise(&diverged_old, "integration/EPC-057-diverged");
    h.git(&["checkout", "-q", "main"]);
    let main_tip = h.commit("main-1.txt", "1", "feat: landed on main");
    h.advertise(&main_tip, "main");
    h.git(&["checkout", "-q", "integration/EPC-057-diverged"]);
    h.git(&[
        "merge",
        "-q",
        "--no-ff",
        "-m",
        "merge: sync main into diverged line",
        &main_tip,
    ]);
    let diverged_head = h.git(&["rev-parse", "HEAD"]);

    let (listing, advertised, answer, anchor, fetch_failed) = (
        OnceCell::new(),
        OnceCell::new(),
        OnceCell::new(),
        OnceCell::new(),
        OnceCell::new(),
    );
    let destination = Destination {
        limits: codeflow_core::git::remote_query::QueryLimits::default(),
        listing: &listing,
        answer: &answer,
        anchor: &anchor,
        fetch_failed: &fetch_failed,
        fork: None,
        url: h.remote.path().to_str(),
        advertised: &advertised,
        namespace: None,
        tracking: None,
        policy: &GitPolicy::default(),
    };
    let diverged_push = PushRef {
        local_ref: "refs/heads/integration/EPC-057-diverged".into(),
        local_sha: diverged_head,
        remote_ref: "refs/heads/integration/EPC-057-diverged".into(),
        remote_sha: diverged_old.clone(),
    };
    let Advertised::Tips(tips) = destination.advertised(h.local.path()) else {
        panic!("expected advertised tips");
    };
    let mut notices = Vec::new();
    let selected = target_base(
        h.local.path(),
        &diverged_push,
        &destination,
        tips,
        &mut notices,
    )
    .unwrap()
    .expect("expected target_base");
    assert_eq!(selected.base, diverged_old);
}

#[test]
fn push_set_protected_integration_line_keeps_existing_tip() {
    let h = History::new();
    let fork = h.git(&["rev-parse", "main"]);
    let main_tip = h.commit("main-1.txt", "1", "feat: landed on main");
    h.advertise(&main_tip, "main");
    h.advertise(&fork, "integration/EPC-057-protected");

    let mut protected_policy = GitPolicy::default();
    protected_policy
        .protected_branches
        .push("integration/EPC-057-protected".into());
    let (listing, advertised, answer, anchor, fetch_failed) = (
        OnceCell::new(),
        OnceCell::new(),
        OnceCell::new(),
        OnceCell::new(),
        OnceCell::new(),
    );
    let protected_dest = Destination {
        limits: codeflow_core::git::remote_query::QueryLimits::default(),
        listing: &listing,
        answer: &answer,
        anchor: &anchor,
        fetch_failed: &fetch_failed,
        fork: None,
        url: h.remote.path().to_str(),
        advertised: &advertised,
        namespace: None,
        tracking: None,
        policy: &protected_policy,
    };
    let protected_push = PushRef {
        local_ref: "refs/heads/integration/EPC-057-protected".into(),
        local_sha: main_tip,
        remote_ref: "refs/heads/integration/EPC-057-protected".into(),
        remote_sha: fork.clone(),
    };
    let Advertised::Tips(tips) = protected_dest.advertised(h.local.path()) else {
        panic!("expected advertised tips");
    };
    let mut notices = Vec::new();
    let selected = target_base(
        h.local.path(),
        &protected_push,
        &protected_dest,
        tips,
        &mut notices,
    )
    .unwrap()
    .expect("expected target_base");
    assert_eq!(selected.base, fork);
}
