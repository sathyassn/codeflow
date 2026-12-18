//! TSK-1690 (issue 929): Codex seats under `cf-guard` and `cf-builder`
//! leave no `/tmp/.git` on a Linux host.
//!
//! `:workspace` makes `/tmp` a writable root, and Codex protects `.git`
//! under every writable root with `--tmpfs /tmp/.git`, which creates the
//! mount point on the host. The managed profile makes `/tmp` read only, so
//! there is no such root. These tests render the managed
//! `.codex/config.toml` the way `codeflow update` writes it for an adopter
//! whose installed copy predates the fix, then check the entry (AC-1) and
//! that nothing else in any shipped profile changed (AC-2).

use std::path::{Path, PathBuf};

use codeflow_core::scaffold::{self, DirSource, InitAnswers, InitOptions, Tier, UpdateOptions};

#[path = "support/git_isolation.rs"]
mod git_isolation;
use git_isolation::isolate_git;

/// The profile entry this task adds.
const SLASH_TMP: &str = ":slash_tmp";

/// The first and last lines of the block the fix adds to
/// `[permissions.cf-guard.filesystem]`: its comment and its entry.
const FIX_FIRST_LINE: &str = "# `/tmp` is read only (TSK-1690, issue 929).";
const FIX_LAST_LINE: &str = "\":slash_tmp\" = \"read\"";

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn text(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

fn write(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

fn shipped_text() -> String {
    text(&repo().join("assets/base/codex/config.toml"))
}

/// The shipped config as it was before the fix: the same text without the
/// fix's comment and entry. Everything else is byte for byte the shipped
/// file, so any other difference in the rendered file is a change this task
/// did not intend.
fn base_text() -> String {
    let shipped = shipped_text();
    let start = shipped
        .find(FIX_FIRST_LINE)
        .expect("the shipped config carries the TSK-1690 comment");
    let end_of_entry = shipped[start..]
        .find(FIX_LAST_LINE)
        .map(|offset| start + offset + FIX_LAST_LINE.len() + 1)
        .expect("the shipped config carries the TSK-1690 entry after its comment");
    let base = format!("{}{}", &shipped[..start], &shipped[end_of_entry..]);
    assert!(
        !filesystem(&parse(&base), "cf-guard").contains_key(SLASH_TMP),
        "the pre-fix cf-guard table still names {SLASH_TMP}"
    );
    base
}

fn parse(text: &str) -> toml::Value {
    toml::from_str(text).unwrap_or_else(|e| panic!("not valid TOML: {e}"))
}

fn profiles(cfg: &toml::Value) -> &toml::value::Table {
    cfg.get("permissions")
        .and_then(toml::Value::as_table)
        .expect("[permissions] table exists")
}

fn profile<'a>(cfg: &'a toml::Value, name: &str) -> &'a toml::value::Table {
    profiles(cfg)
        .get(name)
        .and_then(toml::Value::as_table)
        .unwrap_or_else(|| panic!("[permissions.{name}] exists"))
}

fn filesystem<'a>(cfg: &'a toml::Value, name: &str) -> &'a toml::value::Table {
    profile(cfg, name)
        .get("filesystem")
        .and_then(toml::Value::as_table)
        .unwrap_or_else(|| panic!("[permissions.{name}.filesystem] exists"))
}

/// The access a profile resolves for a top-level filesystem key, following
/// `extends` through the file's own profiles. A built-in parent (a name
/// starting with `:`) ends the walk with no entry.
fn effective(cfg: &toml::Value, name: &str, key: &str) -> Option<String> {
    let mut current = name.to_string();
    for _ in 0..8 {
        let table = profile(cfg, &current);
        if let Some(value) = table
            .get("filesystem")
            .and_then(|fs| fs.get(key))
            .and_then(toml::Value::as_str)
        {
            return Some(value.to_string());
        }
        match table.get("extends").and_then(toml::Value::as_str) {
            Some(parent) if !parent.starts_with(':') => current = parent.to_string(),
            _ => return None,
        }
    }
    panic!("the extends chain from {name} does not end")
}

/// Render the managed `.codex/config.toml` the way `codeflow update` writes
/// it for an adopter whose installed copy and baseline are the pre-fix
/// file, from the real shipped assets.
fn rendered_by_update() -> String {
    isolate_git();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("proj");
    std::fs::create_dir(&root).unwrap();
    git_isolation::own_repository(&root);
    let assets = DirSource::new(repo().join("assets"));
    scaffold::init(
        &assets,
        &root,
        &InitOptions {
            tier: Some(Tier::Minimal),
            force: false,
            binary_version: env!("CARGO_PKG_VERSION").to_string(),
            answers: InitAnswers::default(),
        },
    )
    .unwrap();

    let base = base_text();
    write(&root, ".codex/config.toml", &base);
    write(&root, ".codeflow/.baseline/.codex/config.toml", &base);
    let manifest_path = root.join(".codeflow/manifest.json");
    let mut manifest: serde_json::Value = serde_json::from_str(&text(&manifest_path)).unwrap();
    manifest["files"][".codex/config.toml"]["sha256"] =
        serde_json::Value::from(scaffold::sha256_hex(base.as_bytes()));
    write(
        &root,
        ".codeflow/manifest.json",
        &serde_json::to_string_pretty(&manifest).unwrap(),
    );

    let report = scaffold::update(
        &assets,
        &root,
        &UpdateOptions {
            force: false,
            binary_version: env!("CARGO_PKG_VERSION").to_string(),
            diff_out: None,
        },
    )
    .unwrap();
    assert!(!report.has_conflicts(), "{report}");
    let rendered = text(&root.join(".codex/config.toml"));
    drop(dir);
    rendered
}

/// AC-1: the file `codeflow update` writes makes `/tmp` read only in
/// `cf-guard`, and `cf-builder` inherits it without overriding it.
#[test]
fn update_writes_slash_tmp_read_only_for_cf_guard_and_cf_builder() {
    let rendered_text = rendered_by_update();
    assert_eq!(
        rendered_text,
        shipped_text(),
        "update did not bring the shipped Codex config"
    );
    let rendered = parse(&rendered_text);

    assert_eq!(
        filesystem(&rendered, "cf-guard")
            .get(SLASH_TMP)
            .and_then(toml::Value::as_str),
        Some("read"),
        "[permissions.cf-guard.filesystem] lacks \":slash_tmp\" = \"read\""
    );
    assert_eq!(
        profile(&rendered, "cf-guard")["extends"].as_str(),
        Some(":workspace")
    );

    let builder = profile(&rendered, "cf-builder");
    assert_eq!(builder["extends"].as_str(), Some("cf-guard"));
    assert!(
        !filesystem(&rendered, "cf-builder").contains_key(SLASH_TMP),
        "cf-builder overrides the inherited {SLASH_TMP} entry"
    );

    for name in ["cf-guard", "cf-builder"] {
        assert_eq!(
            effective(&rendered, name, SLASH_TMP).as_deref(),
            Some("read"),
            "{name} does not resolve /tmp to read only"
        );
    }
}

/// AC-2: a row per shipped profile. Every profile in the rendered file is
/// the pre-fix profile, except that `cf-guard`'s filesystem table gains the
/// one `:slash_tmp` entry; no profile gains a write root, and none writes a
/// path under `/tmp`.
#[test]
fn no_other_profile_table_or_write_root_changes() {
    let base = parse(&base_text());
    let rendered = parse(&rendered_by_update());

    let base_names: Vec<&String> = profiles(&base).keys().collect();
    let rendered_names: Vec<&String> = profiles(&rendered).keys().collect();
    assert_eq!(rendered_names, base_names, "the set of profiles changed");
    assert_eq!(
        rendered_names,
        ["cf-builder", "cf-guard"],
        "a new shipped profile needs its own row here"
    );

    for name in rendered_names {
        let before = profile(&base, name);
        let after = profile(&rendered, name);
        for (key, value) in after {
            if key == "filesystem" {
                continue;
            }
            assert_eq!(Some(value), before.get(key), "{name}: `{key}` changed");
        }
        assert_eq!(
            after.len(),
            before.len(),
            "{name}: a table was added or removed"
        );

        let mut expected = filesystem(&base, name).clone();
        if name == "cf-guard" {
            expected.insert(SLASH_TMP.to_string(), toml::Value::from("read"));
        }
        assert_eq!(
            filesystem(&rendered, name),
            &expected,
            "{name}: the filesystem table changed beyond the {SLASH_TMP} entry"
        );

        for (key, value) in filesystem(&rendered, name) {
            let writes = value.as_str() == Some("write");
            let under_tmp = key == ":slash_tmp"
                || key == ":tmpdir"
                || key == "/tmp"
                || key.starts_with("/tmp/")
                || key.starts_with("/private/tmp");
            assert!(!(writes && under_tmp), "{name}: writes {key} under /tmp");
        }
    }

    // Outside `[permissions]`, the rendered file equals the pre-fix file.
    let strip = |cfg: &toml::Value| {
        let mut table = cfg.as_table().unwrap().clone();
        table.remove("permissions");
        table
    };
    assert_eq!(strip(&rendered), strip(&base), "a top-level key changed");
}

/// The baseline copy of this repository's own install carries the entry
/// too, so its next `codeflow update` starts from the fixed file.
#[test]
fn the_baseline_copy_carries_the_entry() {
    let baseline = parse(&text(
        &repo().join(".codeflow/.baseline/.codex/config.toml"),
    ));
    assert_eq!(
        filesystem(&baseline, "cf-guard")
            .get(SLASH_TMP)
            .and_then(toml::Value::as_str),
        Some("read")
    );
    assert!(!filesystem(&baseline, "cf-builder").contains_key(SLASH_TMP));
}
