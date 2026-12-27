use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use codeflow_core::scaffold::sha256_hex;

fn codeflow(root: &Path, home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_codeflow"))
        .args(args)
        .current_dir(root)
        .env("CODEFLOW_HOME", home)
        .env("HOME", home)
        .env("XDG_STATE_HOME", home.join("state"))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .expect("codeflow binary runs")
}

fn output_text(output: &Output) -> String {
    format!(
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
}

fn initialized_fixture() -> Fixture {
    initialized_fixture_for("--standard")
}

fn initialized_fixture_for(tier: &str) -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let initialized = codeflow(&root, &home, &["init", "--yes", tier]);
    assert!(
        initialized.status.success(),
        "{}",
        output_text(&initialized)
    );
    Fixture {
        _temp: temp,
        root,
        home,
    }
}

const PORTAL_STATE: &str = ".codeflow/docs-portal.json";
const MANAGED_PORTAL_FILE: &str = "guide/.node-version";
const USER_PORTAL_FILE: &str = "guide/portal.config.json";

#[derive(Debug, PartialEq, Eq)]
enum EntryContents {
    Directory,
    File(Vec<u8>),
    Symlink(PathBuf),
}

type Snapshot = BTreeMap<PathBuf, (u32, EntryContents)>;

fn snapshot(root: &Path) -> Snapshot {
    fn visit(root: &Path, path: &Path, entries: &mut Snapshot) {
        let metadata = std::fs::symlink_metadata(path).unwrap();
        #[cfg(unix)]
        let mode = {
            use std::os::unix::fs::PermissionsExt;
            metadata.permissions().mode()
        };
        #[cfg(not(unix))]
        let mode = u32::from(metadata.permissions().readonly());
        let contents = if metadata.is_symlink() {
            EntryContents::Symlink(std::fs::read_link(path).unwrap())
        } else if metadata.is_dir() {
            for entry in std::fs::read_dir(path).unwrap() {
                visit(root, &entry.unwrap().path(), entries);
            }
            EntryContents::Directory
        } else {
            EntryContents::File(std::fs::read(path).unwrap())
        };
        entries.insert(
            path.strip_prefix(root).unwrap().to_owned(),
            (mode, contents),
        );
    }

    let mut entries = BTreeMap::new();
    visit(root, root, &mut entries);
    entries
}

#[cfg(unix)]
fn copy_snapshot(root: &Path, snapshot: &Snapshot) {
    use std::os::unix::fs::{symlink, PermissionsExt};

    for (relative, (_, contents)) in snapshot {
        let path = root.join(relative);
        match contents {
            EntryContents::Directory => std::fs::create_dir(path).unwrap(),
            EntryContents::File(bytes) => std::fs::write(path, bytes).unwrap(),
            EntryContents::Symlink(target) => symlink(target, path).unwrap(),
        }
    }
    for (relative, (mode, contents)) in snapshot.iter().rev() {
        if !matches!(contents, EntryContents::Symlink(_)) {
            std::fs::set_permissions(root.join(relative), std::fs::Permissions::from_mode(*mode))
                .unwrap();
        }
    }
}

fn separate_update_home(fixture: &Fixture) -> PathBuf {
    let home = fixture.root.parent().unwrap().join("update-home");
    std::fs::create_dir(&home).unwrap();
    home
}

fn adopted_fixture() -> Fixture {
    let fixture = initialized_fixture();
    let setup = codeflow(
        &fixture.root,
        &fixture.home,
        &["portal", "setup", "--path", "guide"],
    );
    assert!(setup.status.success(), "{}", output_text(&setup));
    fixture
}

fn stale_portal(root: &Path) -> serde_json::Value {
    let state_path = root.join(PORTAL_STATE);
    let mut state: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&state_path).unwrap()).unwrap();
    let historic_user_hash = sha256_hex(b"historical user template\n");
    state["files"]["portal.config.json"]["pristine_sha256"] = historic_user_hash.into();
    let expected = state.clone();
    let old = b"old managed starter content\n";
    state["files"][".node-version"]["pristine_sha256"] = sha256_hex(old).into();
    state["starter_version"] = "1.0.0".into();
    state["generator"]["version"] = "1.0.0".into();
    std::fs::write(state_path, serde_json::to_vec_pretty(&state).unwrap()).unwrap();
    std::fs::write(root.join(MANAGED_PORTAL_FILE), old).unwrap();
    std::fs::write(root.join(USER_PORTAL_FILE), b"{\"project_owned\":true}\n").unwrap();
    expected
}

#[cfg(unix)]
struct ReadOnlyDirectory(PathBuf, std::fs::Permissions);

#[cfg(unix)]
impl ReadOnlyDirectory {
    fn deny_writes(path: PathBuf) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let original = std::fs::metadata(&path).unwrap().permissions();
        let guard = Self(path, original);
        std::fs::set_permissions(&guard.0, std::fs::Permissions::from_mode(0o555)).unwrap();
        let control = guard.0.join("write-control");
        let result = std::fs::write(&control, b"denial control\n");
        if result.is_ok() {
            std::fs::remove_file(control).unwrap();
        }
        assert!(
            result.is_err_and(|error| error.kind() == std::io::ErrorKind::PermissionDenied),
            "fixture did not enforce a write denial at {}",
            guard.0.display()
        );
        guard
    }
}

#[cfg(unix)]
impl Drop for ReadOnlyDirectory {
    fn drop(&mut self) {
        std::fs::set_permissions(&self.0, self.1.clone()).unwrap();
    }
}

#[cfg(unix)]
fn deny_claude_scaffold_writes(root: &Path) -> Vec<ReadOnlyDirectory> {
    const REVIEWER: &str = ".claude/agents/cf-reviewer.md";
    let base = std::fs::read(root.join(".codeflow/.baseline").join(REVIEWER)).unwrap();
    let shipped = "stale resolved upstream reviewer\n";
    let pending = serde_json::json!({
        "old_sha256": sha256_hex(&base),
        "new_sha256": sha256_hex(shipped.as_bytes()),
        "shipped": shipped,
    });
    let pending_path = root.join(".codeflow/.pending-update/.claude/agents/cf-reviewer.md.json");
    std::fs::create_dir_all(pending_path.parent().unwrap()).unwrap();
    std::fs::write(pending_path, serde_json::to_vec(&pending).unwrap()).unwrap();
    std::fs::write(root.join(REVIEWER), b"resolved reviewer content\n").unwrap();
    let pack = root.join(".codeflow/bases").join(REVIEWER);
    std::fs::create_dir_all(pack.parent().unwrap()).unwrap();
    std::fs::write(pack, base).unwrap();

    [
        ".claude/agents",
        ".claude",
        ".codeflow/.baseline/.claude/agents",
        ".codeflow/.baseline/.claude",
        ".codeflow/bases/.claude/agents",
        ".codeflow/bases/.claude",
        ".codeflow/.pending-update/.claude/agents",
        ".codeflow/.pending-update/.claude",
    ]
    .map(|path| ReadOnlyDirectory::deny_writes(root.join(path)))
    .into()
}

#[cfg(unix)]
#[test]
fn portal_only_updates_stale_pins_with_claude_scaffold_writes_denied() {
    let fixture = adopted_fixture();
    let expected = stale_portal(&fixture.root);
    let ordinary = fixture.root.parent().unwrap().join("ordinary-project");
    let ordinary_home = fixture.root.parent().unwrap().join("ordinary-home");
    std::fs::create_dir(&ordinary_home).unwrap();
    copy_snapshot(&ordinary, &snapshot(&fixture.root));
    let _ordinary_denials = deny_claude_scaffold_writes(&ordinary);
    let _denials = deny_claude_scaffold_writes(&fixture.root);
    assert_eq!(snapshot(&ordinary), snapshot(&fixture.root));
    let failed = codeflow(&ordinary, &ordinary_home, &["update"]);
    let failure = output_text(&failed);
    assert!(!failed.status.success(), "{failure}");
    assert!(
        failure.contains(".codeflow/.baseline/.claude/agents"),
        "{failure}"
    );
    assert!(
        failure.to_lowercase().contains("permission denied"),
        "{failure}"
    );

    assert_portal_only_refresh(&fixture, &expected);
}

#[cfg(unix)]
#[test]
fn portal_only_preserves_a_packed_scaffold_manifest() {
    let fixture = adopted_fixture();
    let expected = stale_portal(&fixture.root);
    // Schema 2 records per-entry versions and base locations.
    let manifest = serde_json::json!({
        "schema_version": 2,
        "files": {
            ".claude/agents/cf-reviewer.md": {
                "src": "claude/agents/cf-reviewer.md",
                "ownership": "managed",
                "version": env!("CARGO_PKG_VERSION"),
                "base_source": "pack",
                "exec": false
            }
        }
    });
    std::fs::write(
        fixture.root.join(".codeflow/manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    let _denials = deny_claude_scaffold_writes(&fixture.root);
    assert_portal_only_refresh(&fixture, &expected);
}

#[cfg(unix)]
fn assert_portal_only_refresh(fixture: &Fixture, expected: &serde_json::Value) {
    let home = separate_update_home(fixture);
    let home_before = snapshot(&home);
    let before = snapshot(&fixture.root);
    let updated = codeflow(&fixture.root, &home, &["update", "--portal-only"]);
    assert!(updated.status.success(), "{}", output_text(&updated));

    let after = snapshot(&fixture.root);
    let mut expected_tree = before;
    for path in [PORTAL_STATE, MANAGED_PORTAL_FILE].map(Path::new) {
        let (mode, contents) = &after[path];
        let (expected_mode, previous) = expected_tree.get_mut(path).unwrap();
        assert_eq!(mode, expected_mode, "{}", path.display());
        let EntryContents::File(bytes) = contents else {
            panic!("{} omitted from portal update", path.display());
        };
        *previous = EntryContents::File(bytes.clone());
    }
    assert_eq!(after, expected_tree);
    assert_eq!(snapshot(&home), home_before);
    let actual: serde_json::Value =
        serde_json::from_slice(&std::fs::read(fixture.root.join(PORTAL_STATE)).unwrap()).unwrap();
    assert_eq!(&actual, expected);
    let manifest: serde_json::Value =
        serde_json::from_str(include_str!("../../../assets/docs-portal/manifest.json")).unwrap();
    assert_eq!(actual["starter_version"], manifest["version"]);
    for file in manifest["files"].as_array().unwrap() {
        let path = file["path"].as_str().unwrap();
        let pin = &actual["files"][path];
        assert_eq!(pin["ownership"], file["ownership"], "{path}");
        if file["ownership"] == "managed" {
            let bytes = std::fs::read(fixture.root.join("guide").join(path)).unwrap();
            assert_eq!(pin["pristine_sha256"], sha256_hex(&bytes), "{path}");
        }
    }

    let again = codeflow(&fixture.root, &home, &["update", "--portal-only"]);
    assert!(again.status.success(), "{}", output_text(&again));
    assert_eq!(snapshot(&fixture.root), after);
    assert_eq!(snapshot(&home), home_before);
}

#[test]
fn portal_only_refuses_a_portal_inside_claude() {
    let fixture = initialized_fixture();
    let setup = codeflow(
        &fixture.root,
        &fixture.home,
        &["portal", "setup", "--path", ".claude/guide"],
    );
    assert!(setup.status.success(), "{}", output_text(&setup));
    std::fs::remove_file(fixture.root.join(".claude/guide/.node-version")).unwrap();
    let home = separate_update_home(&fixture);
    let before = snapshot(&fixture.root);
    let home_before = snapshot(&home);
    let output = codeflow(&fixture.root, &home, &["update", "--portal-only"]);
    assert!(!output.status.success(), "{}", output_text(&output));
    assert!(output_text(&output).contains("requires a portal outside .claude"));
    assert_eq!(snapshot(&fixture.root), before);
    assert_eq!(snapshot(&home), home_before);
}

#[test]
fn portal_only_non_adopter_is_an_explicit_no_op() {
    let fixture = initialized_fixture();
    let home = separate_update_home(&fixture);
    let before = snapshot(&fixture.root);
    let home_before = snapshot(&home);
    let output = codeflow(&fixture.root, &home, &["update", "--portal-only"]);
    assert!(output.status.success(), "{}", output_text(&output));
    assert!(output_text(&output).contains("No documentation portal is adopted"));
    assert_eq!(snapshot(&fixture.root), before);
    assert_eq!(snapshot(&home), home_before);
}

#[test]
fn portal_only_refuses_conflicting_flags_and_an_ineligible_binary_before_writes() {
    let fixture = adopted_fixture();
    stale_portal(&fixture.root);
    let home = separate_update_home(&fixture);
    let home_before = snapshot(&home);
    let before = snapshot(&fixture.root);
    for incompatible in [
        &["--pin", "4.0.0"][..],
        &["--force"][..],
        &["--diff", "update-report.txt"][..],
    ] {
        let mut args = vec!["update", "--portal-only"];
        args.extend_from_slice(incompatible);
        let output = codeflow(&fixture.root, &home, &args);
        let message = output_text(&output);
        assert!(!output.status.success(), "{message}");
        assert!(message.contains("cannot be used with"), "{message}");
        assert!(message.contains(incompatible[0]), "{message}");
        assert_eq!(snapshot(&fixture.root), before);
        assert_eq!(snapshot(&home), home_before);
    }

    let project = fixture.root.join(".codeflow/project.toml");
    let mut state: toml::Table = std::fs::read_to_string(&project).unwrap().parse().unwrap();
    state.insert("scaffold_version".into(), "999.0.0".into());
    std::fs::write(&project, state.to_string()).unwrap();
    let pinned = snapshot(&fixture.root);
    let output = codeflow(&fixture.root, &home, &["update", "--portal-only"]);
    assert!(!output.status.success(), "{}", output_text(&output));
    assert!(output_text(&output).contains("older than scaffold_version"));
    assert_eq!(snapshot(&fixture.root), pinned);
    assert_eq!(snapshot(&home), home_before);

    std::fs::remove_file(project).unwrap();
    let uninitialized = snapshot(&fixture.root);
    let output = codeflow(&fixture.root, &home, &["update", "--portal-only"]);
    assert!(!output.status.success(), "{}", output_text(&output));
    assert!(output_text(&output).contains("not a codeflow project"));
    assert_eq!(snapshot(&fixture.root), uninitialized);
    assert_eq!(snapshot(&home), home_before);
}

#[test]
fn portal_only_managed_conflict_keeps_the_initial_tree() {
    let fixture = adopted_fixture();
    stale_portal(&fixture.root);
    std::fs::write(fixture.root.join(MANAGED_PORTAL_FILE), b"project edit\n").unwrap();
    std::fs::remove_file(fixture.root.join("guide/package-lock.json")).unwrap();
    let home = separate_update_home(&fixture);
    let before = snapshot(&fixture.root);
    let home_before = snapshot(&home);
    let output = codeflow(&fixture.root, &home, &["update", "--portal-only"]);
    assert_eq!(output.status.code(), Some(2), "{}", output_text(&output));
    assert!(output_text(&output).contains("transfer --confirm"));
    assert_eq!(snapshot(&fixture.root), before);
    assert_eq!(snapshot(&home), home_before);
}

#[cfg(unix)]
#[test]
fn portal_only_write_denial_keeps_the_initial_tree() {
    let fixture = adopted_fixture();
    stale_portal(&fixture.root);
    let _denial = ReadOnlyDirectory::deny_writes(fixture.root.join("guide"));
    let home = separate_update_home(&fixture);
    let home_before = snapshot(&home);
    let before = snapshot(&fixture.root);
    let output = codeflow(&fixture.root, &home, &["update", "--portal-only"]);
    let failure = output_text(&output);
    assert!(!output.status.success(), "{failure}");
    assert!(
        failure.to_lowercase().contains("permission denied"),
        "{failure}"
    );
    assert_eq!(snapshot(&fixture.root), before);
    assert_eq!(snapshot(&home), home_before);
}

#[test]
fn portal_distribution_is_opt_in_and_hash_only_across_fresh_tiers() {
    for tier in ["--minimal", "--standard", "--full"] {
        let fixture = initialized_fixture_for(tier);
        assert!(!fixture.root.join("guide").exists());
        assert!(!fixture.root.join(".codeflow/docs-portal.json").exists());
        let setup = codeflow(
            &fixture.root,
            &fixture.home,
            &["portal", "setup", "--path", "guide"],
        );
        assert!(setup.status.success(), "{tier}: {}", output_text(&setup));
        let state_path = fixture.root.join(".codeflow/docs-portal.json");
        let state_bytes = std::fs::read(&state_path).unwrap();
        let state: serde_json::Value = serde_json::from_slice(&state_bytes).unwrap();
        assert_eq!(state["schema_version"], 2);
        assert_eq!(state["runtime_ownership"], "managed");
        assert_eq!(state["starter_version"], "2.0.0");
        assert!(state["files"]["scripts/generator.mjs"].is_object());
        for path in [
            "public/portal-chrome.js",
            "scripts/chrome-verify.mjs",
            "src/components/PortalFrame.astro",
            "src/components/PortalSkipLink.astro",
            "src/components/PortalHeader.astro",
            "src/components/PortalColumns.astro",
            "src/components/PortalNav.astro",
            "src/components/PortalTitle.astro",
            "src/components/PortalFooter.astro",
        ] {
            assert_eq!(
                state["files"][path]["ownership"], "managed",
                "{tier}: {path}"
            );
            assert!(
                fixture.root.join("guide").join(path).is_file(),
                "{tier}: {path}"
            );
        }
        assert!(!fixture
            .root
            .join(".codeflow/.docs-portal-baseline")
            .exists());
        let project = std::fs::read(fixture.root.join(".codeflow/project.toml")).unwrap();
        let config_path = fixture.root.join("guide/portal.config.json");
        let config = std::fs::read(&config_path).unwrap();
        for _ in 0..2 {
            let update = codeflow(&fixture.root, &fixture.home, &["update"]);
            assert!(update.status.success(), "{tier}: {}", output_text(&update));
            assert_eq!(std::fs::read(&state_path).unwrap(), state_bytes);
            assert_eq!(std::fs::read(&config_path).unwrap(), config);
            assert_eq!(
                std::fs::read(fixture.root.join(".codeflow/project.toml")).unwrap(),
                project
            );
            assert!(!fixture
                .root
                .join(".codeflow/.docs-portal-baseline")
                .exists());
        }
    }
}

#[test]
fn portal_cli_adopts_reconciles_and_preserves_user_configuration() {
    let fixture = initialized_fixture();

    let first = codeflow(
        &fixture.root,
        &fixture.home,
        &["portal", "setup", "--path", "guide"],
    );
    assert!(first.status.success(), "{}", output_text(&first));
    let first_report = String::from_utf8(first.stdout).unwrap();
    assert!(first_report.contains("guide/package-lock.json"));
    assert!(fixture.root.join("guide/portal.config.json").is_file());
    assert!(fixture.root.join(".codeflow/docs-portal.json").is_file());

    let user_config = "{\"project_owned\":true}\n";
    std::fs::write(fixture.root.join("guide/portal.config.json"), user_config).unwrap();
    let second = codeflow(
        &fixture.root,
        &fixture.home,
        &["portal", "setup", "--path", "guide"],
    );
    assert!(second.status.success(), "{}", output_text(&second));
    assert_eq!(
        std::fs::read_to_string(fixture.root.join("guide/portal.config.json")).unwrap(),
        user_config
    );

    let updated = codeflow(&fixture.root, &fixture.home, &["update"]);
    assert!(updated.status.success(), "{}", output_text(&updated));
    assert_eq!(
        std::fs::read_to_string(fixture.root.join("guide/portal.config.json")).unwrap(),
        user_config
    );
}

#[test]
fn portal_cli_fails_closed_before_mutating_unsafe_or_uninitialized_roots() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&home).unwrap();

    let uninitialized = codeflow(&root, &home, &["portal", "setup", "--path", "guide"]);
    assert!(!uninitialized.status.success());
    assert!(
        String::from_utf8_lossy(&uninitialized.stderr).contains("not a codeflow project"),
        "{}",
        output_text(&uninitialized)
    );
    assert!(!root.join("guide").exists());

    let fixture = initialized_fixture();
    let unsafe_path = codeflow(
        &fixture.root,
        &fixture.home,
        &["portal", "setup", "--path", "../escape"],
    );
    assert!(!unsafe_path.status.success());
    assert!(
        String::from_utf8_lossy(&unsafe_path.stderr).contains("invalid portal path"),
        "{}",
        output_text(&unsafe_path)
    );
    assert!(!fixture.root.parent().unwrap().join("escape").exists());
}

#[test]
fn portal_validation_cli_reports_missing_evidence_without_running_project_code() {
    let fixture = initialized_fixture();
    let setup = codeflow(
        &fixture.root,
        &fixture.home,
        &["portal", "setup", "--path", "guide"],
    );
    assert!(setup.status.success(), "{}", output_text(&setup));

    let marker = fixture.root.join("project-code-ran");
    std::fs::write(
        fixture.root.join("guide/package.json"),
        format!(
            "{{\"scripts\":{{\"prevalidate\":\"touch {}\"}}}}\n",
            marker.display()
        ),
    )
    .unwrap();
    let validated = codeflow(
        &fixture.root,
        &fixture.home,
        &["validate", "--portal", "guide", "--docs"],
    );
    assert!(!validated.status.success());
    assert!(
        String::from_utf8_lossy(&validated.stderr).contains("evidence.json"),
        "{}",
        output_text(&validated)
    );
    assert!(!marker.exists(), "portal validation executed project code");
}

#[test]
fn portal_transfer_requires_confirmation_and_preserves_runtime_after_updates() {
    let fixture = initialized_fixture();
    let setup = codeflow(
        &fixture.root,
        &fixture.home,
        &["portal", "setup", "--path", "guide"],
    );
    assert!(setup.status.success(), "{}", output_text(&setup));
    let state = fixture.root.join(".codeflow/docs-portal.json");
    let before = std::fs::read(&state).unwrap();
    let unconfirmed = codeflow(&fixture.root, &fixture.home, &["portal", "transfer"]);
    assert!(!unconfirmed.status.success());
    assert_eq!(std::fs::read(&state).unwrap(), before);
    std::fs::write(
        fixture.root.join("guide/astro.config.mjs"),
        "// project fork\n",
    )
    .unwrap();
    std::fs::remove_file(fixture.root.join("guide/package-lock.json")).unwrap();
    std::fs::remove_file(fixture.root.join("guide/portal.config.json")).unwrap();
    let transferred = codeflow(
        &fixture.root,
        &fixture.home,
        &["portal", "transfer", "--confirm"],
    );
    assert!(
        transferred.status.success(),
        "{}",
        output_text(&transferred)
    );
    let frozen = std::fs::read(&state).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&frozen).unwrap();
    assert_eq!(json["runtime_ownership"], "transferred");
    assert_eq!(json["schema_version"], 2);
    for args in [
        vec!["portal", "transfer", "--confirm"],
        vec!["portal", "setup", "--path", "guide"],
        vec!["update"],
    ] {
        let output = codeflow(&fixture.root, &fixture.home, &args);
        assert!(output.status.success(), "{}", output_text(&output));
        assert!(output_text(&output).contains("project-owned"));
        assert_eq!(std::fs::read(&state).unwrap(), frozen);
        assert_eq!(
            std::fs::read(fixture.root.join("guide/astro.config.mjs")).unwrap(),
            b"// project fork\n"
        );
        assert!(!fixture.root.join("guide/package-lock.json").exists());
        assert!(!fixture.root.join("guide/portal.config.json").exists());
    }
}

#[test]
fn portal_conflict_is_nonzero_without_state_advance_or_repair() {
    let fixture = initialized_fixture();
    assert!(codeflow(
        &fixture.root,
        &fixture.home,
        &["portal", "setup", "--path", "guide"]
    )
    .status
    .success());
    std::fs::write(
        fixture.root.join("guide/package-lock.json"),
        "project lockfile\n",
    )
    .unwrap();
    std::fs::remove_file(fixture.root.join("guide/.node-version")).unwrap();
    let before = std::fs::read(fixture.root.join(".codeflow/docs-portal.json")).unwrap();
    let conflict = codeflow(
        &fixture.root,
        &fixture.home,
        &["portal", "setup", "--path", "guide"],
    );
    assert_eq!(
        conflict.status.code(),
        Some(2),
        "{}",
        output_text(&conflict)
    );
    assert!(output_text(&conflict).contains("transfer --confirm"));
    assert_eq!(
        std::fs::read(fixture.root.join(".codeflow/docs-portal.json")).unwrap(),
        before
    );
    assert_eq!(
        std::fs::read(fixture.root.join("guide/package-lock.json")).unwrap(),
        b"project lockfile\n"
    );
    assert!(!fixture.root.join("guide/.node-version").exists());
}

#[test]
fn portal_transfer_has_no_root_selection_or_implicit_adoption() {
    let fixture = initialized_fixture();
    let missing = codeflow(
        &fixture.root,
        &fixture.home,
        &["portal", "transfer", "--confirm"],
    );
    assert!(!missing.status.success());
    assert!(!fixture.root.join(".codeflow/docs-portal.json").exists());
    let extra = codeflow(
        &fixture.root,
        &fixture.home,
        &["portal", "transfer", "--confirm", "--path", "guide"],
    );
    assert!(!extra.status.success());
    assert!(!fixture.root.join("guide").exists());
}
