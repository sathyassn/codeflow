//! Exercise the built CLI against real local Git histories.

use std::path::Path;
use std::process::Command;

use git2::{Repository, RepositoryInitOptions, Signature};

const SPEC: &str = "## Outcome\n\nMaintainers see the import count.\n\n\
    ## Failure boundaries\n\nA malformed row fails the import before any records are written.\n";

fn repository(branch: &str) -> (tempfile::TempDir, Repository) {
    let dir = tempfile::tempdir().unwrap();
    let repo = Repository::init_opts(
        dir.path(),
        RepositoryInitOptions::new()
            .initial_head("main")
            .unwrap()
            .external_template(false),
    )
    .unwrap();
    std::fs::create_dir(dir.path().join(".codeflow")).unwrap();
    std::fs::write(
        dir.path().join(".codeflow/review-notes.md"),
        "Check imports.\n".repeat(50),
    )
    .unwrap();
    std::fs::write(dir.path().join("task.md"), SPEC).unwrap();
    commit(&repo, "legacy history");
    {
        let base = repo.head().unwrap().peel_to_commit().unwrap();
        repo.branch(branch, &base, false).unwrap();
    }
    repo.set_head(&format!("refs/heads/{branch}")).unwrap();
    (dir, repo)
}

fn commit(repo: &Repository, message: &str) {
    let mut index = repo.index().unwrap();
    index
        .add_all(["."], git2::IndexAddOption::DEFAULT, None)
        .unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    index.write().unwrap();
    let signature = Signature::now("Contributor", "contributor@example.test").unwrap();
    let parents = repo
        .head()
        .ok()
        .map(|reference| reference.peel_to_commit().unwrap());
    let parents: Vec<_> = parents.iter().collect();
    repo.commit(
        Some("HEAD"),
        &signature,
        &signature,
        message,
        &tree,
        &parents,
    )
    .unwrap();
}

fn run(root: &Path, args: &[&str], expected_exit: i32) -> String {
    let result = Command::new(env!("CARGO_BIN_EXE_codeflow"))
        .args(["pr", "preflight"])
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    let stdout = String::from_utf8(result.stdout).unwrap();
    assert_eq!(
        result.status.code(),
        Some(expected_exit),
        "{stdout}\n{}",
        String::from_utf8_lossy(&result.stderr)
    );
    stdout
}

#[test]
fn clean_branch_passes_in_both_modes_at_the_size_limits() {
    let (dir, repo) = repository("feat/import");
    for number in 0..15 {
        std::fs::write(
            dir.path().join(format!("part-{number}.txt")),
            "row\n".repeat(100),
        )
        .unwrap();
    }
    commit(&repo, "feat: add import parts");
    let shadow = run(dir.path(), &["--spec", "task.md"], 0);
    for check in [
        "worktree",
        "branch",
        "base",
        "commits",
        "review-notes",
        "outcomes-and-failure-boundaries",
        "diff-size",
    ] {
        assert!(shadow.contains(&format!("ok Passed {check} |")), "{shadow}");
    }
    assert!(
        shadow.contains("15 changed file(s), 1500 added or removed line(s)"),
        "{shadow}"
    );
    assert!(shadow.contains("SHADOW findings | 0"), "{shadow}");
    assert!(run(dir.path(), &["--spec", "task.md", "--strict"], 0).contains("STRICT findings | 0"));
}

#[test]
fn strict_passes_without_optional_review_notes() {
    let (dir, repo) = repository("feat/import");
    std::fs::remove_file(dir.path().join(".codeflow/review-notes.md")).unwrap();
    commit(&repo, "chore: remove optional review notes");
    let strict = run(dir.path(), &["--spec", "task.md", "--strict"], 0);
    assert!(strict.contains("ok Passed review-notes |"), "{strict}");
    assert!(strict.contains("STRICT findings | 0"), "{strict}");
}

#[test]
fn shadow_warns_and_strict_fails_for_the_same_findings() {
    let (dir, repo) = repository("scratch");
    std::fs::write(
        dir.path().join(".codeflow/review-notes.md"),
        "Review input.\n".repeat(51),
    )
    .unwrap();
    std::fs::write(
        dir.path().join("task.md"),
        "## Outcome\n\nMaintainers see the count.\n\n## Failure boundaries\n\n<!-- TODO -->\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("rows.txt"), "row\n".repeat(1501)).unwrap();
    commit(&repo, "bad message");
    // Include a clean head after the bad commit to check the whole branch range.
    commit(&repo, "fix: follow up on import");
    std::fs::write(dir.path().join("untracked.txt"), "untracked\n").unwrap();
    let shadow = run(dir.path(), &["--spec", "task.md"], 0);
    let strict = run(dir.path(), &["--spec", "task.md", "--strict"], 1);
    for check in [
        "worktree",
        "branch",
        "commits",
        "review-notes",
        "outcomes-and-failure-boundaries",
        "diff-size",
    ] {
        assert!(
            shadow.contains(&format!("! Shadow warning {check} |")),
            "{shadow}"
        );
        assert!(strict.contains(&format!("x Failed {check} |")), "{strict}");
    }
    assert!(shadow.contains("1 of 2 commit(s)"), "{shadow}");
    assert!(shadow.contains("Use two-pass review"), "{shadow}");
}

#[test]
fn reports_file_count_and_missing_inputs() {
    let (dir, repo) = repository("feat/import");
    for number in 0..16 {
        std::fs::write(dir.path().join(format!("part-{number}.txt")), "row\n").unwrap();
    }
    commit(&repo, "feat: add parts");
    std::fs::remove_file(dir.path().join(".codeflow/review-notes.md")).unwrap();
    let shadow = run(dir.path(), &["--base", "main"], 0);
    assert!(shadow.contains("ok Passed review-notes |"), "{shadow}");
    assert!(
        shadow.contains("! Shadow warning outcomes-and-failure-boundaries |"),
        "{shadow}"
    );
    assert!(shadow.contains("! Shadow warning diff-size |"), "{shadow}");
    assert!(
        shadow.contains("16 changed file(s), 16 added or removed line(s)"),
        "{shadow}"
    );
}
