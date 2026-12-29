//! CLI coverage for `codeflow work release <id>`.
use super::{cli, fixture, git, record, succeeds, text, with_bare_origin, write};
use std::path::{Path, PathBuf};

fn commit(root: &Path, message: &str) {
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", message]);
}

fn claim_branch(root: &Path, id: &str) -> String {
    let prefix = format!("task/{id}-");
    git(root, &["branch", "--format=%(refname:short)"])
        .lines()
        .find(|line| line.starts_with(&prefix))
        .unwrap_or_default()
        .to_string()
}

fn extract_field(output: &str, label: &str) -> Option<String> {
    output.lines().find_map(|line| {
        line.trim()
            .strip_prefix(label)
            .map(|value| value.trim().to_string())
    })
}

#[test]
fn release_clean_claim_branch_at_target_tip_deletes_branch() {
    let dir = fixture();
    let root = dir.path();

    succeeds(&cli(root, &["work", "claim", "TSK-001"], None));
    let branch = claim_branch(root, "TSK-001");
    assert_eq!(branch, "task/TSK-001-work-tsk-001");
    let claim_ref = format!("refs/codeflow/claims/{branch}");
    assert!(!git(root, &["rev-parse", "--verify", &claim_ref]).is_empty());

    let out = cli(root, &["work", "release", "TSK-001"], None);
    succeeds(&out);
    assert!(
        claim_branch(root, "TSK-001").is_empty(),
        "local claim branch should be deleted: {}",
        text(&out)
    );
    let check_ref = std::process::Command::new("git")
        .args(["rev-parse", "--verify", "--quiet", &claim_ref])
        .current_dir(root)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .output()
        .unwrap();
    assert!(
        !check_ref.status.success(),
        "claim metadata ref should be deleted"
    );

    // Cancelled task record that was previously claimed also releases cleanly.
    succeeds(&cli(root, &["work", "claim", "TSK-001"], None));
    write(
        root,
        "project-management/tasks/TSK-001.md",
        &record("TSK-001", "[]").replace("status: todo", "status: cancelled"),
    );
    commit(root, "docs: cancel TSK-001");
    let out = cli(root, &["work", "release", "TSK-001"], None);
    succeeds(&out);
    assert!(claim_branch(root, "TSK-001").is_empty());
}

#[test]
fn release_refuses_claim_branch_with_unmerged_commit() {
    let dir = fixture();
    let root = dir.path();

    succeeds(&cli(root, &["work", "claim", "TSK-001"], None));
    let branch = claim_branch(root, "TSK-001");
    git(root, &["switch", "-q", &branch]);
    write(root, "src/unmerged.rs", "pub fn unmerged() {}\n");
    commit(root, "feat: add unmerged work");
    let extra_sha = git(root, &["rev-parse", "HEAD"]);
    git(root, &["switch", "-q", "main"]);

    let out = cli(root, &["work", "release", "TSK-001"], None);
    assert!(!out.status.success(), "must refuse unmerged commit");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("1 unmerged commit") && stderr.contains(&extra_sha),
        "expected commit count and SHA in refusal: {stderr}"
    );
    assert_eq!(git(root, &["rev-parse", &branch]), extra_sha);
}

#[test]
fn release_preserves_dirty_linked_worktree_with_verified_patch() {
    let dir = fixture();
    let root = dir.path();
    write(root, "src/tracked.rs", "pub fn original() -> i32 { 1 }\n");
    commit(root, "feat: add tracked file");

    succeeds(&cli(root, &["work", "claim", "TSK-001"], None));
    let branch = claim_branch(root, "TSK-001");

    let wt_parent = tempfile::tempdir().unwrap();
    let wt = wt_parent.path().join("wt-tsk-001");
    git(
        root,
        &["worktree", "add", "-q", wt.to_str().unwrap(), &branch],
    );

    // Dirty both a tracked file and an untracked file in the linked worktree.
    write(&wt, "src/tracked.rs", "pub fn original() -> i32 { 42 }\n");
    write(&wt, "notes/scratch.txt", "keep these edits safe\n");

    let out = cli(root, &["work", "release", "TSK-001"], None);
    succeeds(&out);
    let stdout = String::from_utf8_lossy(&out.stdout);

    let bundle_dir_str = extract_field(&stdout, "recovery bundle:")
        .unwrap_or_else(|| panic!("missing recovery bundle path in stdout:\n{stdout}"));
    let manifest_path_str = extract_field(&stdout, "recovery manifest:")
        .unwrap_or_else(|| panic!("missing recovery manifest path in stdout:\n{stdout}"));
    let printed_sha = extract_field(&stdout, "recovery sha256:")
        .unwrap_or_else(|| panic!("missing recovery sha256 in stdout:\n{stdout}"));
    let bundle_dir = PathBuf::from(&bundle_dir_str);
    let manifest_path = PathBuf::from(&manifest_path_str);
    assert!(
        bundle_dir.is_dir(),
        "recovery bundle missing: {bundle_dir_str}"
    );
    assert!(
        manifest_path.is_file(),
        "recovery manifest missing: {manifest_path_str}"
    );
    assert!(
        !bundle_dir.starts_with(&wt),
        "recovery bundle must live outside the cleaned worktree"
    );

    let manifest_bytes = std::fs::read(&manifest_path).unwrap();
    assert!(
        !manifest_bytes.is_empty(),
        "recovery manifest must be non-empty"
    );
    let actual_sha = codeflow_core::scaffold::sha256_hex(&manifest_bytes);
    assert_eq!(
        actual_sha, printed_sha,
        "printed sha256 must match manifest file"
    );

    // Branch is deleted and linked worktree is detached and clean.
    assert!(claim_branch(root, "TSK-001").is_empty());
    assert!(git(&wt, &["branch", "--show-current"]).is_empty());
    assert!(git(&wt, &["status", "--porcelain"]).is_empty());

    // Restore the recovery bundle back onto the detached worktree.
    codeflow_core::workgraph::work_release::restore_recovery_bundle(&bundle_dir, &wt).unwrap();
    assert_eq!(
        std::fs::read_to_string(wt.join("src/tracked.rs")).unwrap(),
        "pub fn original() -> i32 { 42 }\n"
    );
    assert_eq!(
        std::fs::read_to_string(wt.join("notes/scratch.txt")).unwrap(),
        "keep these edits safe\n"
    );
}

/// The bundle saves no system mark, so both streams name the file: standard
/// error before the reset, standard output with the bundle.
#[cfg(target_os = "macos")]
#[test]
fn release_names_a_file_that_loses_its_quarantine_mark() {
    let dir = fixture();
    let root = dir.path();
    succeeds(&cli(root, &["work", "claim", "TSK-001"], None));
    let branch = claim_branch(root, "TSK-001");
    let wt_parent = tempfile::tempdir().unwrap();
    let wt = wt_parent.path().join("wt-tsk-001");
    git(
        root,
        &["worktree", "add", "-q", wt.to_str().unwrap(), &branch],
    );
    write(&wt, "notes/download.txt", "from the web\n");
    let marked = std::process::Command::new("/usr/bin/xattr")
        .args(["-w", "com.apple.quarantine", "0081;00000000;test;"])
        .arg(wt.join("notes/download.txt"))
        .status()
        .unwrap();
    assert!(marked.success());

    let out = cli(root, &["work", "release", "TSK-001"], None);
    succeeds(&out);
    for (stream, label) in [
        (&out.stderr, "does not save the system marks of"),
        (&out.stdout, "system marks not in the recovery bundle:"),
    ] {
        let stream = String::from_utf8_lossy(stream);
        assert!(
            stream.lines().any(|line| line.contains(label)
                && line.contains("notes/download.txt")
                && line.contains("com.apple.quarantine")),
            "{stream}"
        );
    }
}

#[test]
fn release_refuses_protected_branch_and_complete_task() {
    let dir = fixture();
    let root = dir.path();

    // Direct protected branch names are refused.
    for protected in ["main", "master", "integration/EPC-001-line"] {
        let out = cli(root, &["work", "release", protected], None);
        assert!(!out.status.success(), "must refuse {protected}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("protected"),
            "expected protected refusal for {protected}: {stderr}"
        );
    }

    // Misconfigured policy removing protected_branches still cannot delete integration/*.
    write(
        root,
        ".codeflow/policy.json",
        r#"{"git":{"protected_branches":[],"branch_prefixes":["task/","integration/"]}}"#,
    );
    commit(root, "chore: misconfigure policy");
    git(root, &["branch", "integration/TSK-001-line"]);
    let out = cli(root, &["work", "release", "TSK-001"], None);
    assert!(!out.status.success(), "must refuse integration/* floor");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("protected"), "{stderr}");
    assert_eq!(
        git(root, &["branch", "--list", "integration/TSK-001-line"]),
        "integration/TSK-001-line"
    );
    git(root, &["branch", "-D", "integration/TSK-001-line"]);

    // Policy protecting a specific task branch is honored.
    write(
        root,
        ".codeflow/policy.json",
        r#"{"git":{"protected_branches":["main","task/TSK-001-*"]}}"#,
    );
    commit(root, "chore: protect TSK-001 branch");
    git(root, &["branch", "task/TSK-001-protected"]);
    let out = cli(root, &["work", "release", "TSK-001"], None);
    assert!(!out.status.success(), "must refuse policy-protected branch");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("protected"), "{stderr}");
    assert_eq!(claim_branch(root, "TSK-001"), "task/TSK-001-protected");

    // Reset policy, mark TSK-001 complete on main -> must refuse.
    write(
        root,
        ".codeflow/policy.json",
        r#"{"git":{"protected_branches":["main"]}}"#,
    );
    write(
        root,
        "project-management/tasks/TSK-001.md",
        &record("TSK-001", "[]").replace("status: todo", "status: complete"),
    );
    commit(root, "docs: mark TSK-001 complete");
    let out = cli(root, &["work", "release", "TSK-001"], None);
    assert!(!out.status.success(), "must refuse complete task");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("complete"), "{stderr}");
    assert_eq!(claim_branch(root, "TSK-001"), "task/TSK-001-protected");
}

#[test]
fn release_handles_remote_claim_and_ambiguous_branches() {
    let dir = fixture();
    let root = dir.path();
    let _origin = with_bare_origin(root);

    succeeds(&cli(root, &["work", "claim", "TSK-001"], None));
    let branch = claim_branch(root, "TSK-001");
    assert!(!branch.is_empty());
    let remote_ref = format!("refs/heads/{branch}");
    assert!(git(root, &["ls-remote", "--heads", "origin", &branch]).contains(&remote_ref));

    // Without --remote: deletes local branch, keeps claim provenance for --remote,
    // and notes the remaining remote branch.
    let claim_ref = format!("refs/codeflow/claims/{branch}");
    let local_only = cli(root, &["work", "release", "TSK-001"], None);
    succeeds(&local_only);
    assert!(claim_branch(root, "TSK-001").is_empty());
    assert!(git(root, &["ls-remote", "--heads", "origin", &branch]).contains(&remote_ref));
    assert!(
        !git(root, &["rev-parse", "--verify", &claim_ref]).is_empty(),
        "claim metadata ref must remain while remote branch still exists"
    );
    let stdout = String::from_utf8_lossy(&local_only.stdout);
    assert!(stdout.contains("--remote"), "{stdout}");

    // With --remote: deletes the origin branch and then deletes claim provenance last.
    let remote_del = cli(root, &["work", "release", "TSK-001", "--remote"], None);
    succeeds(&remote_del);
    assert!(git(root, &["ls-remote", "--heads", "origin", &branch]).is_empty());
    let check_ref = std::process::Command::new("git")
        .args(["rev-parse", "--verify", "--quiet", &claim_ref])
        .current_dir(root)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .output()
        .unwrap();
    assert!(
        !check_ref.status.success(),
        "claim metadata ref must be deleted once remote branch is also removed"
    );

    // Ambiguous multiple claim branches fail closed without deleting either.
    git(root, &["branch", "task/TSK-001-first"]);
    git(root, &["branch", "task/TSK-001-second"]);
    let ambig = cli(root, &["work", "release", "TSK-001"], None);
    assert!(!ambig.status.success(), "must refuse ambiguous branches");
    let stderr = String::from_utf8_lossy(&ambig.stderr);
    assert!(
        stderr.contains("multiple") || stderr.contains("ambiguous"),
        "{stderr}"
    );
    assert_eq!(
        git(root, &["branch", "--list", "task/TSK-001-first"]),
        "task/TSK-001-first"
    );
    assert_eq!(
        git(root, &["branch", "--list", "task/TSK-001-second"]),
        "task/TSK-001-second"
    );
}

#[test]
fn release_refuses_merged_pr_branch_and_in_progress_task() {
    let dir = fixture();
    let root = dir.path();

    // Branch whose commit merged into main via --no-ff (holds a merged PR).
    succeeds(&cli(root, &["work", "claim", "TSK-001"], None));
    let branch = claim_branch(root, "TSK-001");
    git(root, &["switch", "-q", &branch]);
    write(root, "src/merged.rs", "pub fn merged() {}\n");
    commit(root, "feat: deliver work");
    git(root, &["switch", "-q", "main"]);
    git(root, &["merge", "--no-ff", "-qm", "merge PR", &branch]);

    let merged_out = cli(root, &["work", "release", "TSK-001"], None);
    assert!(!merged_out.status.success(), "must refuse merged PR branch");
    let stderr = String::from_utf8_lossy(&merged_out.stderr);
    assert!(
        stderr.contains("merged") || stderr.contains("landed"),
        "expected merged/landed refusal: {stderr}"
    );
    assert_eq!(claim_branch(root, "TSK-001"), branch);

    // Task with explicit in_progress status on target is refused.
    let dir2 = fixture();
    let root2 = dir2.path();
    write(
        root2,
        "project-management/tasks/TSK-001.md",
        &record("TSK-001", "[]").replace("status: todo", "status: in_progress"),
    );
    commit(root2, "docs: set in_progress");
    git(root2, &["branch", "task/TSK-001-active"]);
    let active_out = cli(root2, &["work", "release", "TSK-001"], None);
    assert!(!active_out.status.success(), "must refuse in_progress task");
    let stderr2 = String::from_utf8_lossy(&active_out.stderr);
    assert!(stderr2.contains("in_progress"), "{stderr2}");
    assert_eq!(claim_branch(root2, "TSK-001"), "task/TSK-001-active");
}

#[test]
#[allow(clippy::too_many_lines)]
fn release_f1_preserves_staged_unstaged_cancelling_and_special_untracked() {
    let dir = fixture();
    let root = dir.path();
    write(root, "src/both.rs", "base v1\n");
    write(root, "src/cancel.rs", "same\n");
    commit(root, "feat: add baseline files");

    succeeds(&cli(root, &["work", "claim", "TSK-001"], None));
    let branch = claim_branch(root, "TSK-001");

    let wt_parent = tempfile::tempdir().unwrap();
    let wt = wt_parent.path().join("wt-f1");
    git(
        root,
        &["worktree", "add", "-q", wt.to_str().unwrap(), &branch],
    );

    // (a) Different staged vs unstaged edits on the same file.
    write(&wt, "src/both.rs", "staged v2\n");
    git(&wt, &["add", "src/both.rs"]);
    write(&wt, "src/both.rs", "unstaged v3\n");

    // (b) Cancelling staged + unstaged edits relative to HEAD.
    write(&wt, "src/cancel.rs", "staged cancel\n");
    git(&wt, &["add", "src/cancel.rs"]);
    write(&wt, "src/cancel.rs", "same\n");

    // (c) Untracked text file with spaces and quotes in path.
    // Windows forbids `"` in NTFS filenames, so use single quotes there.
    #[cfg(unix)]
    let quoted_rel = "notes/my \"quoted\" file.txt";
    #[cfg(not(unix))]
    let quoted_rel = "notes/my 'quoted' file.txt";
    write(&wt, quoted_rel, "quoted content\n");

    // (d) Untracked binary/non-UTF-8 executable file.
    let binary_bytes: Vec<u8> = vec![0x00, 0xff, 0xfe, 0x80, 0x01, 0x7f, b'\n'];
    let bin_path = wt.join("bin/blob.bin");
    std::fs::create_dir_all(bin_path.parent().unwrap()).unwrap();
    std::fs::write(&bin_path, &binary_bytes).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&bin_path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    // (e) Untracked symlink.
    #[cfg(unix)]
    {
        let link_path = wt.join("links/target_link");
        std::fs::create_dir_all(link_path.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink("../src/both.rs", &link_path).unwrap();
    }

    let out = cli(root, &["work", "release", "TSK-001"], None);
    succeeds(&out);
    let stdout = String::from_utf8_lossy(&out.stdout);

    let bundle_dir_str = extract_field(&stdout, "recovery bundle:")
        .unwrap_or_else(|| panic!("missing recovery bundle path in stdout:\n{stdout}"));
    let manifest_path_str = extract_field(&stdout, "recovery manifest:")
        .unwrap_or_else(|| panic!("missing recovery manifest path in stdout:\n{stdout}"));
    let manifest_sha = extract_field(&stdout, "recovery sha256:")
        .unwrap_or_else(|| panic!("missing recovery sha256 in stdout:\n{stdout}"));

    let bundle_dir = PathBuf::from(&bundle_dir_str);
    let manifest_path = PathBuf::from(&manifest_path_str);
    assert!(bundle_dir.is_dir(), "bundle dir missing: {bundle_dir_str}");
    assert!(
        manifest_path.is_file(),
        "manifest missing: {manifest_path_str}"
    );
    assert!(!bundle_dir.starts_with(&wt));

    let manifest_bytes = std::fs::read(&manifest_path).unwrap();
    assert_eq!(
        codeflow_core::scaffold::sha256_hex(&manifest_bytes),
        manifest_sha
    );
    let manifest: serde_json::Value = serde_json::from_slice(&manifest_bytes).unwrap();
    let staged_file = bundle_dir.join(manifest["staged_patch"]["file"].as_str().unwrap());
    let unstaged_file = bundle_dir.join(manifest["unstaged_patch"]["file"].as_str().unwrap());
    assert!(staged_file.is_file());
    assert!(unstaged_file.is_file());

    // Round-trip staged and unstaged edits via git apply onto the clean detached worktree.
    git(&wt, &["apply", "--index", staged_file.to_str().unwrap()]);
    git(&wt, &["apply", unstaged_file.to_str().unwrap()]);
    assert_eq!(git(&wt, &["show", ":src/both.rs"]), "staged v2");
    assert_eq!(
        std::fs::read_to_string(wt.join("src/both.rs")).unwrap(),
        "unstaged v3\n"
    );
    assert_eq!(git(&wt, &["show", ":src/cancel.rs"]), "staged cancel");
    assert_eq!(
        std::fs::read_to_string(wt.join("src/cancel.rs")).unwrap(),
        "same\n"
    );

    // Round-trip untracked entries from manifest.json.
    let untracked = manifest["untracked"].as_array().unwrap();
    let mut restored_quoted = false;
    let mut restored_binary = false;
    #[cfg(unix)]
    let mut restored_symlink = false;
    for entry in untracked {
        let kind = entry["kind"].as_str().unwrap();
        let rel = entry["path"].as_str().unwrap();
        let dest = wt.join(rel);
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
        if kind == "file" {
            let blob_rel = entry["bundle_file"].as_str().unwrap();
            let blob_bytes = std::fs::read(bundle_dir.join(blob_rel)).unwrap();
            assert_eq!(
                codeflow_core::scaffold::sha256_hex(&blob_bytes),
                entry["sha256"].as_str().unwrap()
            );
            std::fs::write(&dest, &blob_bytes).unwrap();
            if rel == quoted_rel {
                assert_eq!(blob_bytes, b"quoted content\n");
                restored_quoted = true;
            } else if rel == "bin/blob.bin" {
                assert_eq!(blob_bytes, binary_bytes);
                #[cfg(unix)]
                assert_eq!(entry["mode"].as_str().unwrap(), "100755");
                #[cfg(not(unix))]
                assert_eq!(entry["mode"].as_str().unwrap(), "100644");
                restored_binary = true;
            }
        } else if kind == "symlink" {
            let target = entry["target"].as_str().unwrap();
            if rel == "links/target_link" {
                assert_eq!(target, "../src/both.rs");
                #[cfg(unix)]
                {
                    std::os::unix::fs::symlink(target, &dest).unwrap();
                    assert_eq!(
                        std::fs::read_link(&dest).unwrap(),
                        PathBuf::from("../src/both.rs")
                    );
                    restored_symlink = true;
                }
            }
        }
    }
    assert!(
        restored_quoted,
        "quoted untracked text file must round-trip"
    );
    assert!(
        restored_binary,
        "binary executable untracked file must round-trip"
    );
    #[cfg(unix)]
    assert!(restored_symlink, "untracked symlink must round-trip");
}

#[test]
fn release_f2_refuses_symbolic_claim_ref() {
    let dir = fixture();
    let root = dir.path();
    let main_sha = git(root, &["rev-parse", "refs/heads/main"]);
    git(
        root,
        &[
            "symbolic-ref",
            "refs/heads/task/TSK-001-sym",
            "refs/heads/main",
        ],
    );

    let out = cli(root, &["work", "release", "TSK-001"], None);
    assert!(!out.status.success(), "must refuse symbolic claim ref");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("symbolic"), "{stderr}");
    assert_eq!(git(root, &["rev-parse", "refs/heads/main"]), main_sha);
}

#[test]
fn release_f3_refuses_root_and_invoking_checkout_and_symlink_recovery() {
    let dir = fixture();
    let root = dir.path();
    succeeds(&cli(root, &["work", "claim", "TSK-001"], None));
    let branch = claim_branch(root, "TSK-001");

    // (a) Checked out in root checkout.
    git(root, &["switch", "-q", &branch]);
    let out_root = cli(root, &["work", "release", "TSK-001"], None);
    assert!(!out_root.status.success(), "must refuse root checkout");
    assert_eq!(git(root, &["branch", "--show-current"]), branch);

    // (b) Invoked from linked worktree on claim branch.
    git(root, &["switch", "-q", "main"]);
    let wt_parent = tempfile::tempdir().unwrap();
    let wt = wt_parent.path().join("wt-invoking");
    git(
        root,
        &["worktree", "add", "-q", wt.to_str().unwrap(), &branch],
    );
    let out_wt = cli(&wt, &["work", "release", "TSK-001"], None);
    assert!(
        !out_wt.status.success(),
        "must refuse invoking linked worktree"
    );
    assert_eq!(git(&wt, &["branch", "--show-current"]), branch);

    // (c) Symlinked recovery dir refused with zero writes outside commondir.
    #[cfg(unix)]
    {
        write(&wt, "dirty.txt", "keep\n");
        let outside = tempfile::tempdir().unwrap();
        let codeflow_dir = root.join(".git").join("codeflow");
        std::fs::create_dir_all(&codeflow_dir).unwrap();
        std::os::unix::fs::symlink(outside.path(), codeflow_dir.join("recovery")).unwrap();
        let out_sym = cli(root, &["work", "release", "TSK-001"], None);
        assert!(
            !out_sym.status.success(),
            "must refuse symlinked recovery dir"
        );
        let stderr = String::from_utf8_lossy(&out_sym.stderr);
        assert!(stderr.contains("symlink"), "{stderr}");
        assert!(std::fs::read_dir(outside.path()).unwrap().next().is_none());
    }
}

#[cfg(unix)]
#[test]
fn release_f4_failed_remote_lease_prints_recovery_on_stderr_and_keeps_local_intact() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = fixture();
    let root = dir.path();
    let origin = with_bare_origin(root);

    succeeds(&cli(root, &["work", "claim", "TSK-001"], None));
    let branch = claim_branch(root, "TSK-001");
    let claim_ref = format!("refs/codeflow/claims/{branch}");

    // Dirty linked worktree on the claim branch.
    let wt_parent = tempfile::tempdir().unwrap();
    let wt = wt_parent.path().join("wt-f4");
    git(
        root,
        &["worktree", "add", "-q", wt.to_str().unwrap(), &branch],
    );
    write(&wt, "draft.txt", "must not lose on lease failure\n");

    // Prepare a separate commit in the bare origin object store so our git wrapper
    // can advance origin's ref right before `git push --force-with-lease`.
    let other_clone = tempfile::tempdir().unwrap();
    git(other_clone.path(), &["init", "-q", "-b", "main"]);
    git(other_clone.path(), &["config", "user.name", "t"]);
    git(
        other_clone.path(),
        &["config", "user.email", "t@example.test"],
    );
    git(
        other_clone.path(),
        &["remote", "add", "origin", origin.path().to_str().unwrap()],
    );
    git(other_clone.path(), &["fetch", "-q", "origin", &branch]);
    git(
        other_clone.path(),
        &["checkout", "-q", "-B", &branch, "FETCH_HEAD"],
    );
    write(other_clone.path(), "race.txt", "concurrent remote push\n");
    commit(other_clone.path(), "feat: concurrent remote commit");
    let race_sha = git(other_clone.path(), &["rev-parse", "HEAD"]);
    // Push the commit object into a scratch ref on origin (leaving claim branch at old OID until push time).
    git(
        other_clone.path(),
        &["push", "-q", "origin", "HEAD:refs/heads/other-race"],
    );

    let bin = tempfile::tempdir().unwrap();
    let real = std::process::Command::new("sh")
        .args(["-c", "command -v git"])
        .output()
        .unwrap();
    let real_git = String::from_utf8(real.stdout).unwrap();
    let real_git = real_git.trim();
    let origin_path = origin.path().to_str().unwrap();
    let script = format!(
        "#!/bin/sh\nfor arg do\n if [ \"$arg\" = push ]; then\n  '{real_git}' -C '{origin_path}' update-ref 'refs/heads/{branch}' '{race_sha}'\n  break\n fi\ndone\nexec '{real_git}' \"$@\"\n"
    );
    write(bin.path(), "git", &script);
    std::fs::set_permissions(
        bin.path().join("git"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();

    let out = cli(
        root,
        &["work", "release", "TSK-001", "--remote"],
        Some(bin.path()),
    );
    assert!(
        !out.status.success(),
        "must fail when remote lease is rejected"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);

    // Recovery bundle path and matching SHA-256 MUST be printed on stderr.
    let manifest_path_str = extract_field(&stderr, "recovery manifest:")
        .unwrap_or_else(|| panic!("missing recovery manifest on stderr:\n{stderr}"));
    let printed_sha = extract_field(&stderr, "recovery sha256:")
        .unwrap_or_else(|| panic!("missing recovery sha256 on stderr:\n{stderr}"));
    let manifest_bytes = std::fs::read(&manifest_path_str).unwrap();
    assert_eq!(
        codeflow_core::scaffold::sha256_hex(&manifest_bytes),
        printed_sha
    );

    // Local branch, claim base, and linked worktree remain intact for resume.
    assert_eq!(claim_branch(root, "TSK-001"), branch);
    assert!(!git(root, &["rev-parse", "--verify", &claim_ref]).is_empty());
    assert_eq!(git(&wt, &["branch", "--show-current"]), branch);
    assert_eq!(
        std::fs::read_to_string(wt.join("draft.txt")).unwrap(),
        "must not lose on lease failure\n"
    );
}

#[test]
fn release_f5_fast_forward_bare_branch_and_live_origin_without_tracking_ref() {
    // (a) Fast-forward landing past recorded claim base must be refused.
    let dir = fixture();
    let root = dir.path();
    succeeds(&cli(root, &["work", "claim", "TSK-001"], None));
    let branch = claim_branch(root, "TSK-001");
    git(root, &["switch", "-q", &branch]);
    write(root, "src/ff.rs", "pub fn ff() {}\n");
    commit(root, "feat: fast-forward delivery");
    git(root, &["switch", "-q", "main"]);
    git(root, &["merge", "--ff-only", "-q", &branch]);

    let ff_out = cli(root, &["work", "release", "TSK-001"], None);
    assert!(
        !ff_out.status.success(),
        "must refuse fast-forward landing past claim base"
    );
    assert_eq!(claim_branch(root, "TSK-001"), branch);

    // (b) Bare task/TSK-001-* branch without claim metadata must be refused.
    let dir2 = fixture();
    let root2 = dir2.path();
    git(root2, &["branch", "task/TSK-001-bare"]);
    let bare_out = cli(root2, &["work", "release", "TSK-001"], None);
    assert!(
        !bare_out.status.success(),
        "must refuse bare branch without claim metadata"
    );
    assert_eq!(claim_branch(root2, "TSK-001"), "task/TSK-001-bare");

    // (c1) --remote with absent tracking ref detects unmerged commit on live origin and refuses.
    let dir3 = fixture();
    let root3 = dir3.path();
    let origin3 = with_bare_origin(root3);
    succeeds(&cli(root3, &["work", "claim", "TSK-001"], None));
    let branch3 = claim_branch(root3, "TSK-001");

    // Push an unmerged commit to origin from a separate repo so root3 has no local knowledge of it.
    let peer = tempfile::tempdir().unwrap();
    git(peer.path(), &["init", "-q", "-b", "main"]);
    git(peer.path(), &["config", "user.name", "t"]);
    git(peer.path(), &["config", "user.email", "t@example.test"]);
    git(
        peer.path(),
        &["remote", "add", "origin", origin3.path().to_str().unwrap()],
    );
    git(peer.path(), &["fetch", "-q", "origin", &branch3]);
    git(
        peer.path(),
        &["checkout", "-q", "-B", &branch3, "FETCH_HEAD"],
    );
    write(peer.path(), "remote_only.rs", "pub fn remote_only() {}\n");
    commit(peer.path(), "feat: remote-only unmerged commit");
    git(peer.path(), &["push", "-q", "origin", &branch3]);

    // Delete local remote-tracking ref so r1 would not know origin holds the branch.
    git(
        root3,
        &[
            "update-ref",
            "-d",
            &format!("refs/remotes/origin/{branch3}"),
        ],
    );

    let out_c1 = cli(root3, &["work", "release", "TSK-001", "--remote"], None);
    assert!(
        !out_c1.status.success(),
        "must contact live origin and refuse unmerged commit on origin"
    );
    assert_eq!(claim_branch(root3, "TSK-001"), branch3);
    assert!(!git(root3, &["ls-remote", "--heads", "origin", &branch3]).is_empty());

    // (c2) --remote with absent tracking ref contacts live origin at base and deletes origin branch.
    let dir4 = fixture();
    let root4 = dir4.path();
    let _origin4 = with_bare_origin(root4);
    succeeds(&cli(root4, &["work", "claim", "TSK-001"], None));
    let branch4 = claim_branch(root4, "TSK-001");
    git(
        root4,
        &[
            "update-ref",
            "-d",
            &format!("refs/remotes/origin/{branch4}"),
        ],
    );

    let out_c2 = cli(root4, &["work", "release", "TSK-001", "--remote"], None);
    succeeds(&out_c2);
    assert!(claim_branch(root4, "TSK-001").is_empty());
    assert!(
        git(root4, &["ls-remote", "--heads", "origin", &branch4]).is_empty(),
        "live origin branch must be deleted even when local tracking ref was absent"
    );
}

#[test]
fn release_r3_item3_retains_claim_base_without_tracking_ref_and_refuses_post_capture_edit() {
    // (b) Local-only release with origin configured and absent local tracking ref
    // MUST retain refs/codeflow/claims/<branch> so a follow-up --remote succeeds.
    let dir = fixture();
    let root = dir.path();
    let _origin = with_bare_origin(root);

    succeeds(&cli(root, &["work", "claim", "TSK-001"], None));
    let branch = claim_branch(root, "TSK-001");
    let claim_ref = format!("refs/codeflow/claims/{branch}");
    // Remove local remote-tracking ref while origin still holds the remote branch.
    git(
        root,
        &["update-ref", "-d", &format!("refs/remotes/origin/{branch}")],
    );

    let local_only = cli(root, &["work", "release", "TSK-001"], None);
    succeeds(&local_only);
    assert!(claim_branch(root, "TSK-001").is_empty());
    assert!(
        !git(root, &["rev-parse", "--verify", &claim_ref]).is_empty(),
        "claim metadata ref must be retained when origin exists and remote absence was not proven"
    );

    // Follow-up --remote must succeed using the retained claim provenance and clean up both.
    let remote_followup = cli(root, &["work", "release", "TSK-001", "--remote"], None);
    succeeds(&remote_followup);
    assert!(git(root, &["ls-remote", "--heads", "origin", &branch]).is_empty());
    let check_ref = std::process::Command::new("git")
        .args(["rev-parse", "--verify", "--quiet", &claim_ref])
        .current_dir(root)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .output()
        .unwrap();
    assert!(
        !check_ref.status.success(),
        "claim metadata ref should be deleted once --remote confirms origin deletion"
    );

    // (a) Edits appearing in the linked worktree AFTER recovery capture (e.g. while
    // remote push runs) must cause pre-clean verification to refuse before reset/clean,
    // printing the saved recovery bundle + SHA-256 and preserving the new edit.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;

        let dir2 = fixture();
        let root2 = dir2.path();
        let _origin2 = with_bare_origin(root2);

        succeeds(&cli(root2, &["work", "claim", "TSK-001"], None));
        let branch2 = claim_branch(root2, "TSK-001");

        let wt_parent = tempfile::tempdir().unwrap();
        let wt = wt_parent.path().join("wt-r3-post-capture");
        git(
            root2,
            &["worktree", "add", "-q", wt.to_str().unwrap(), &branch2],
        );
        write(&wt, "draft.txt", "initial dirty draft\n");

        let bin = tempfile::tempdir().unwrap();
        let real = std::process::Command::new("sh")
            .args(["-c", "command -v git"])
            .output()
            .unwrap();
        let real_git = String::from_utf8(real.stdout).unwrap();
        let real_git = real_git.trim();
        let wt_str = wt.to_str().unwrap();
        // Inject a new untracked edit right when `git push` runs (after recovery capture,
        // right before local worktree cleanup).
        let script = format!(
            "#!/bin/sh\nfor arg do\n if [ \"$arg\" = push ]; then\n  printf 'late edit after capture\\n' > '{wt_str}/late_edit.txt'\n  break\n fi\ndone\nexec '{real_git}' \"$@\"\n"
        );
        write(bin.path(), "git", &script);
        std::fs::set_permissions(
            bin.path().join("git"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();

        let out = cli(
            root2,
            &["work", "release", "TSK-001", "--remote"],
            Some(bin.path()),
        );
        assert!(
            !out.status.success(),
            "must refuse cleanup when worktree changes after recovery capture"
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        let manifest_path_str = extract_field(&stderr, "recovery manifest:")
            .unwrap_or_else(|| panic!("missing recovery manifest on stderr:\n{stderr}"));
        let printed_sha = extract_field(&stderr, "recovery sha256:")
            .unwrap_or_else(|| panic!("missing recovery sha256 on stderr:\n{stderr}"));
        let manifest_bytes = std::fs::read(&manifest_path_str).unwrap();
        assert_eq!(
            codeflow_core::scaffold::sha256_hex(&manifest_bytes),
            printed_sha
        );
        assert_eq!(
            std::fs::read_to_string(wt.join("late_edit.txt")).unwrap(),
            "late edit after capture\n",
            "post-capture edit must NOT be wiped by reset/clean"
        );
        assert_eq!(
            std::fs::read_to_string(wt.join("draft.txt")).unwrap(),
            "initial dirty draft\n",
            "existing dirty worktree must NOT be wiped when pre-clean verification refuses"
        );
    }
}
