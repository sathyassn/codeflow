//! AC-9: counts at the Git boundary, including the merge rule's added text.

use super::{check, git::Git, r22_fixture::*, ref_inventory::RecordBlobs};

const OTHER: &[u8] = b"---\nid: TSK-001\nuid: 00000000-0000-4000-8000-000000000002\n---\n";

fn fixture(tips: usize) -> (tempfile::TempDir, git2::Repository, String, String) {
    let (dir, repo, base) = repository(b"README.md", b"base");
    repo.reference("refs/heads/codeflow/registry", base, true, "fixture")
        .unwrap();
    let head = crate::git::add_commit(&repo, &[(TASK, TEXT)]);
    for n in 0..tips {
        let text = if n % 2 == 0 { OTHER } else { TEXT };
        let tip = crate::git::add_commit(
            &repo,
            &[(TASK, text), (b"README.md", n.to_string().as_bytes())],
        );
        repo.reference(&format!("refs/heads/topic-{n:03}"), tip, true, "fixture")
            .unwrap();
    }
    // Only the topic tips hold records. The range head need not have a ref.
    repo.reference("refs/heads/main", base, true, "fixture")
        .unwrap();
    (dir, repo, base.to_string(), head.to_string())
}

/// The merge rule's uniqueness findings over [`fixture`], in ref order.
fn assert_uniqueness(report: &check::Report, tips: usize) {
    let expected: Vec<_> = (0..tips)
        .filter(|n| n % 2 == 0)
        .map(|n| format!("uniqueness: TSK-001 also exists on topic-{n:03} as a different record (project-management/tasks/TSK-001.md); renumber this one with `codeflow ids retarget TSK-001`"))
        .collect();
    assert_eq!(
        report
            .blocks
            .iter()
            .filter(|line| line.starts_with("uniqueness:"))
            .cloned()
            .collect::<Vec<_>>(),
        expected
    );
    assert!(!report.passed());
}

/// The listing/read children, and the record blob ids read, sorted, with an
/// id that was read twice listed twice.
fn record_reads(git: &Git, repo: &git2::Repository) -> (usize, Vec<String>) {
    let reads = git.reads.borrow();
    let children = reads
        .children
        .iter()
        .filter(|args| args.starts_with("ls-tree ") || args.starts_with("cat-file "))
        .count();
    let record_blobs = record_blob_ids(repo);
    let mut blobs: Vec<_> = reads
        .blobs
        .iter()
        .filter(|oid| record_blobs.contains(oid))
        .cloned()
        .collect();
    blobs.sort();
    (children, blobs)
}

/// The ids of the two record blobs [`fixture`] holds, sorted.
fn record_blob_ids(repo: &git2::Repository) -> Vec<String> {
    let mut ids = [TEXT, OTHER].map(|text| repo.blob(text).unwrap().to_string());
    ids.sort();
    ids.to_vec()
}

fn measured(tips: usize, merge: bool) -> (usize, usize) {
    let (dir, repo, base, head) = fixture(tips);
    let git = Git::new(dir.path());
    if merge {
        assert_uniqueness(&check::merge_rule(&git, &base, &head).unwrap(), tips);
    } else {
        let report = check::check(&git, None).unwrap();
        assert!(report.passed(), "{report:?}");
    }
    let (children, blobs) = record_reads(&git, &repo);
    eprintln!(
        "AC-9 merge={merge} tips={tips} listing/read children={children} record blob reads={}",
        blobs.len()
    );
    (children, blobs.len())
}

/// Both judgments on one cache, as `ids check --base --head` runs them.
fn measured_combined(tips: usize) -> usize {
    let (dir, repo, base, head) = fixture(tips);
    let separate = [
        check::check(&Git::new(dir.path()), None).unwrap(),
        check::merge_rule(&Git::new(dir.path()), &base, &head).unwrap(),
    ];
    let git = Git::new(dir.path());
    let mut blobs = RecordBlobs::default();
    let combined = [
        check::check_with(&git, None, &mut blobs).unwrap(),
        check::merge_rule_with(&git, &base, &head, &mut blobs).unwrap(),
    ];
    assert_eq!(format!("{combined:?}"), format!("{separate:?}"));
    assert_uniqueness(&combined[1], tips);
    let (children, read) = record_reads(&git, &repo);
    eprintln!(
        "AC-9 combined tips={tips} listing/read children={children} record blob reads={}",
        read.len()
    );
    assert_eq!(
        read,
        record_blob_ids(&repo),
        "each record blob is read once"
    );
    children
}

#[test]
fn ac9_combined_judgments_have_fixed_children_and_read_each_blob_once() {
    assert_eq!(measured_combined(5), measured_combined(50));
}

/// A blob missing on a tip refuses in the first judgment, and a cache that
/// the refusal left behind does not hide it from the second.
#[test]
fn ac9_combined_judgments_keep_the_missing_tip_blob_refusal() {
    let (dir, repo, base, head) = fixture(5);
    let oid = repo.blob(OTHER).unwrap();
    remove_blob(&repo, OTHER);
    let expected = format!(
        "git cat-file: requested blob {oid} is missing; repair the repository objects, then retry"
    );
    let git = Git::new(dir.path());
    let mut blobs = RecordBlobs::default();
    let first = check::check_with(&git, None, &mut blobs).unwrap_err();
    assert_eq!(first.to_string(), expected);
    let second = check::merge_rule_with(&git, &base, &head, &mut blobs).unwrap_err();
    assert_eq!(second.to_string(), expected);
}

/// A blob missing from the range alone passes the first judgment and refuses
/// in the second, as the merge rule refuses on its own.
#[test]
fn ac9_combined_judgments_keep_the_missing_range_blob_refusal() {
    let (dir, repo, base, head) = fixture(1);
    remove_blob(&repo, TEXT);
    let alone = check::merge_rule(&Git::new(dir.path()), &base, &head).unwrap_err();
    let task = std::str::from_utf8(TASK).unwrap();
    assert_eq!(
        alone.to_string(),
        format!("git cat-file: requested blob {head}:{task} is missing; repair the repository objects, then retry")
    );
    let git = Git::new(dir.path());
    let mut blobs = RecordBlobs::default();
    assert!(check::check_with(&git, None, &mut blobs).unwrap().passed());
    let error = check::merge_rule_with(&git, &base, &head, &mut blobs).unwrap_err();
    assert_eq!(error.to_string(), alone.to_string());
}

#[test]
fn ac9_merge_rule_has_fixed_children_and_reads_each_blob_once() {
    let small = measured(5, true);
    let large = measured(50, true);
    assert_eq!(small, large);
    assert_eq!(large.1, 2);
}

#[test]
fn ac9_ids_check_has_fixed_children_and_reads_each_blob_once() {
    let small = measured(5, false);
    let large = measured(50, false);
    assert_eq!(small, large);
    assert_eq!(large.1, 2);
}

#[test]
fn ac9_missing_record_blob_keeps_the_refusal() {
    let (dir, repo, base, head) = fixture(5);
    let oid = repo.blob(OTHER).unwrap();
    remove_blob(&repo, OTHER);
    let expected = format!(
        "git cat-file: requested blob {oid} is missing; repair the repository objects, then retry"
    );
    for result in [
        check::merge_rule(&Git::new(dir.path()), &base, &head),
        check::check(&Git::new(dir.path()), None),
    ] {
        assert!(result.unwrap_err().to_string().contains(&expected));
    }
}

fn measured_uidless(tips: usize, merge: bool) -> (usize, usize) {
    const OLD: &[u8] = b"---\nid: TSK-001\n---\nold record\n";
    const LEGACY: &[u8] = b"---\nid: TSK-001\n---\nnew record\n";
    let (dir, repo, base) = repository(b"README.md", b"base");
    crate::git::add_commit(&repo, &[(TASK, OLD)]);
    repo.index()
        .unwrap()
        .remove_path(std::path::Path::new(std::str::from_utf8(TASK).unwrap()))
        .unwrap();
    crate::git::add_commit(&repo, &[(b"README.md", b"removed")]);
    let head = crate::git::add_commit(&repo, &[(TASK, LEGACY)]);
    for n in 0..tips {
        let tip = crate::git::add_commit(
            &repo,
            &[(TASK, LEGACY), (b"README.md", n.to_string().as_bytes())],
        );
        repo.reference(&format!("refs/heads/topic-{n:03}"), tip, true, "fixture")
            .unwrap();
    }
    repo.reference("refs/heads/main", base, true, "fixture")
        .unwrap();

    let mut entry = super::entry::Entry::issued(
        super::entry::RegId::parse("TSK-001").unwrap(),
        "00000000-0000-4000-8000-000000000001".into(),
        "Legacy record",
        "fixture",
        "main",
    );
    entry.introduced = head.to_string();
    let blob = repo.blob(entry.render().as_bytes()).unwrap();
    let mut numbers = repo.treebuilder(None).unwrap();
    numbers.insert("001.toml", blob, 0o100_644).unwrap();
    let mut kinds = repo.treebuilder(None).unwrap();
    kinds
        .insert("TSK", numbers.write().unwrap(), 0o040_000)
        .unwrap();
    let mut root = repo.treebuilder(None).unwrap();
    root.insert("ids", kinds.write().unwrap(), 0o040_000)
        .unwrap();
    let tree = repo.find_tree(root.write().unwrap()).unwrap();
    let who = git2::Signature::now("Test", "test@example.test").unwrap();
    repo.commit(
        Some("refs/heads/codeflow/registry"),
        &who,
        &who,
        "registry",
        &tree,
        &[],
    )
    .unwrap();

    let git = Git::new(dir.path());
    let report = if merge {
        check::merge_rule(&git, &base.to_string(), &head.to_string()).unwrap()
    } else {
        check::check(&git, None).unwrap()
    };
    assert!(report.passed(), "{report:?}");
    assert!(report.warns.is_empty(), "{report:?}");
    if merge {
        assert!(report
            .info
            .iter()
            .any(|line| line == "bound by provenance: TSK-001 (no uid before backfill)"));
    }
    let reads = git.reads.borrow();
    let children = reads
        .children
        .iter()
        .filter(|args| args.starts_with("ls-tree ") || args.starts_with("cat-file "))
        .count();
    let oid = repo.blob(LEGACY).unwrap().to_string();
    let blobs = reads.blobs.iter().filter(|blob| **blob == oid).count();
    eprintln!("AC-9 UID-less merge={merge} tips={tips} listing/read children={children} record blob reads={blobs}");
    (children, blobs)
}

#[test]
fn ac9_uidless_merge_rule_has_fixed_listing_children() {
    let small = measured_uidless(5, true);
    let large = measured_uidless(50, true);
    assert_eq!(small, large);
    assert_eq!(large.1, 1);
}

#[test]
fn ac9_uidless_ids_check_has_fixed_listing_children() {
    let small = measured_uidless(5, false);
    let large = measured_uidless(50, false);
    assert_eq!(small, large);
    assert_eq!(large.1, 1);
}

/// Tree listings take the revision names `git ls-tree` takes: an abbreviated
/// id and a hex-looking branch name list the same records as the full id.
#[test]
fn listings_resolve_abbreviated_ids_and_hex_like_branch_names() {
    let (dir, repo, commit) = repository(TASK, TEXT);
    repo.reference("refs/heads/cafe", commit, true, "fixture")
        .unwrap();
    let git = Git::new(dir.path());
    let full = commit.to_string();
    let listing = |rev: &str| {
        super::ref_inventory::list_at(&git, rev, &super::entry::RECORD_ROOTS)
            .map(|copies| {
                copies
                    .into_iter()
                    .map(|copy| (copy.blob, copy.path))
                    .collect::<Vec<_>>()
            })
            .map_err(|error| error.to_string())
    };
    let expected = listing(&full);
    assert_eq!(
        expected.as_ref().map(Vec::len),
        Ok(1),
        "full id {full}: {expected:?}"
    );
    // Compare both names in one assertion so a failure reports each of them.
    let revs = [&full[..12], "cafe"];
    assert_eq!(
        revs.map(|rev| (rev, listing(rev))),
        revs.map(|rev| (rev, expected.clone())),
    );
}

/// A full-length id names one object. When that object is missing, the
/// listing refuses even if a ref of the same name exists, as `git ls-tree`
/// refuses.
#[test]
fn listings_bind_a_full_hex_id_to_the_exact_object() {
    let (dir, repo, commit) = repository(TASK, TEXT);
    let missing = "1111111111111111111111111111111111111111";
    assert!(repo
        .find_object(git2::Oid::from_str(missing).unwrap(), None)
        .is_err());
    repo.reference(&format!("refs/heads/{missing}"), commit, true, "fixture")
        .unwrap();
    let git = Git::new(dir.path());
    let result = super::ref_inventory::list_at(&git, missing, &super::entry::RECORD_ROOTS);
    assert!(
        result.is_err(),
        "a missing object id resolved through a ref of the same name: {result:?}"
    );
}
