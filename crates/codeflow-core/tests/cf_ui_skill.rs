//! Verification for the shipped `cf-ui` skill (TSK-1841):
//! - `assets/base/agents/skills/cf-ui/` matches `ui/skill/small.py` output byte for byte;
//! - no text file of the small edition names `ui/look` without `.codeflow/` before it,
//!   and every `.codeflow/ui/look/...` path named exists in the installed look;
//! - installed by the scaffold engine into a test repository (`[ui] parts = ["skill"]`),
//!   absent without `[ui]`, no symlinks, no baseline copies for `.codeflow/ui/**`,
//!   `scripts/look.py` finds `.codeflow/ui/look` without `look.txt`, and from both
//!   agent trees `new.py` + `check.py` + `bundle.py` pass while a literal colour is refused;
//! - `ui/skill/scripts/test_check.py` and `ui/skill/examples/*.html` pass from `ui/skill/`;
//! - licences travel with fonts and icons, and only the five public themes ship;
//! - the look comparison checks all five themes' light and dark values, weights, spaces
//!   and shadows between `ui/skill/assets/` and `ui/look/`, failing with theme, name and
//!   both values when any differ.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use codeflow_core::scaffold::state::{InstalledManifest, ProjectState};
use codeflow_core::scaffold::{
    sha256_hex, update, AssetRoot, DirSource, ScaffoldManifest, Tier, UiPart, UpdateOptions,
};

const PUBLIC_THEMES: [&str; 5] = ["almanac", "clear", "console", "ember", "mulberry"];

fn repo_root() -> PathBuf {
    plain_path(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .expect("repo root resolves"),
    )
}

/// `canonicalize` on Windows gives a `\\?\D:\...` path, in which `/` does not
/// separate folders. The scripts join with `/`, so they get `D:\...`.
fn plain_path(path: PathBuf) -> PathBuf {
    let plain = path
        .to_str()
        .and_then(|text| text.strip_prefix(r"\\?\"))
        .filter(|rest| !rest.starts_with(r"UNC\"))
        .map(PathBuf::from);
    plain.unwrap_or(path)
}

fn full_skill_dir() -> PathBuf {
    repo_root().join("ui/skill")
}

fn small_skill_dir() -> PathBuf {
    repo_root().join("assets/base/agents/skills/cf-ui")
}

fn pointer_skill_file() -> PathBuf {
    repo_root().join("assets/base/agents/cf-ui-SKILL.md")
}

fn ui_look_dir() -> PathBuf {
    repo_root().join("ui/look")
}

fn read_text(path: &Path) -> String {
    std::fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()))
}

/// Walks every regular file under `dir`.
fn walk_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir)
        .unwrap_or_else(|error| panic!("cannot list {}: {error}", dir.display()))
    {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            out.extend(walk_files(&path));
        } else {
            out.push(path);
        }
    }
    out.sort();
    out
}

fn copy_tree(from: &Path, to: &Path) {
    for src in walk_files(from) {
        let rel = src.strip_prefix(from).expect("under source");
        let dst = to.join(rel);
        std::fs::create_dir_all(dst.parent().expect("parent")).expect("mkdir");
        std::fs::copy(&src, &dst).expect("copy file");
    }
}

fn assert_no_symlinks(dir: &Path) {
    if !dir.exists() {
        return;
    }
    for entry in std::fs::read_dir(dir).expect("read dir") {
        let path = entry.expect("dir entry").path();
        let meta = std::fs::symlink_metadata(&path).expect("symlink_metadata");
        assert!(
            !meta.file_type().is_symlink(),
            "unexpected symlink installed at {}",
            path.display()
        );
        if meta.file_type().is_dir() {
            assert_no_symlinks(&path);
        }
    }
}

fn tree_stats(dir: &Path) -> (usize, u64) {
    let files = walk_files(dir);
    let bytes: u64 = files
        .iter()
        .map(|p| std::fs::metadata(p).expect("file metadata").len())
        .sum();
    (files.len(), bytes)
}

/// Extracts every `.codeflow/ui/look/...` path mentioned in `text`.
fn extract_look_paths(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let prefix = ".codeflow/ui/look/";
    let mut rest = text;
    while let Some((_, after)) = rest.split_once(prefix) {
        let end = after
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '-' | '_')))
            .unwrap_or(after.len());
        let rel = after[..end].trim_end_matches('.');
        if !rel.is_empty() {
            out.insert(rel.to_string());
        }
        rest = &after[end..];
    }
    out
}

/// Extracts every bare `ui/look` occurrence that is NOT preceded by `.codeflow/`.
fn bare_ui_look_lines(text: &str) -> Vec<(usize, String)> {
    let mut bad = Vec::new();
    for (idx, line) in text.lines().enumerate() {
        let bytes = line.as_bytes();
        let needle = b"ui/look";
        let mut pos = 0;
        while let Some(found) = line[pos..].find("ui/look") {
            let start = pos + found;
            let preceded_by_codeflow = start >= 10 && &bytes[start - 10..start] == b".codeflow/";
            let prev_is_path = start > 0
                && matches!(
                    bytes[start - 1],
                    b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_' | b'-' | b'/' | b'.'
                );
            let after_idx = start + needle.len();
            let next_is_word = after_idx < bytes.len()
                && matches!(
                    bytes[after_idx],
                    b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_' | b'-'
                );
            if !preceded_by_codeflow && !prev_is_path && !next_is_word {
                bad.push((idx + 1, line.trim().to_string()));
                break;
            }
            pos = start + needle.len();
        }
    }
    bad
}

fn seed_project(root: &Path, ui_toml: Option<&str>) {
    std::fs::create_dir_all(root.join(".git")).expect("git marker");
    ProjectState {
        schema_version: 1,
        tier: Tier::Standard,
        scaffold_version: "4.4.0".to_string(),
        stack: "rust".to_string(),
        areas: vec!["core".to_string()],
        policy_armed: true,
        git_hooks: "wired".to_string(),
        permission_preset: "default".to_string(),
        product_one_liner: "fixture".to_string(),
        release_rules: Some(1),
        file_size_rule: None,
    }
    .store(root)
    .expect("store ProjectState");
    if let Some(extra) = ui_toml {
        let path = ProjectState::path(root);
        let mut text = read_text(&path);
        text.push('\n');
        text.push_str(extra);
        std::fs::write(&path, text).expect("append [ui] config");
    }
}

fn set_ui_toml(root: &Path, ui_toml: Option<&str>) {
    let path = ProjectState::path(root);
    let text = read_text(&path);
    let mut table: toml::Table = toml::from_str(&text).expect("parse project.toml");
    table.remove("ui");
    let mut rewritten = toml::to_string_pretty(&table).expect("serialize project.toml");
    if let Some(extra) = ui_toml {
        rewritten.push('\n');
        rewritten.push_str(extra);
    }
    std::fs::write(&path, rewritten).expect("rewrite project.toml");
}

#[test]
fn cf_ui_manifest_has_unique_dests_and_single_look_source() {
    let root = repo_root();
    assert!(
        !root.join("assets/base/ui").exists(),
        "assets/base/ui must not exist: ui/ (AssetRoot::Ui) is the single source for the look"
    );
    let manifest =
        ScaffoldManifest::load(&DirSource::new(root.join("assets"))).expect("manifest loads");

    let mut seen_ui_dests = BTreeSet::new();
    let mut look_entries = 0usize;
    let mut skill_entries = 0usize;
    for entry in &manifest.entries {
        if entry.ui_parts.is_empty() {
            continue;
        }
        assert!(
            seen_ui_dests.insert(entry.dest.clone()),
            "duplicate manifest dest for cf-ui entry: {}",
            entry.dest
        );
        if entry.dest.starts_with(".codeflow/ui/look/") {
            look_entries += 1;
            assert_eq!(
                entry.source,
                AssetRoot::Ui,
                "look entry {} must read from source = \"ui\"",
                entry.dest
            );
            assert!(
                entry.ui_parts.contains(&UiPart::Skill) && entry.ui_parts.contains(&UiPart::Web),
                "shared look entry {} must belong to both skill and web parts",
                entry.dest
            );
        } else if entry.dest.starts_with(".codeflow/ui/cf-ui/")
            || entry.dest.ends_with("/cf-ui/SKILL.md")
        {
            skill_entries += 1;
            assert_eq!(
                entry.source,
                AssetRoot::Base,
                "skill entry {} must read from assets/base",
                entry.dest
            );
            assert_eq!(
                entry.ui_parts,
                vec![UiPart::Skill],
                "skill entry {} must belong to skill part",
                entry.dest
            );
        }
    }
    assert_eq!(look_entries, 32, "expected 32 shared look entries");
    assert_eq!(
        skill_entries, 60,
        "expected 60 skill entries (2 pointers + 58 small edition)"
    );
}

#[test]
fn cf_ui_small_edition_matches_generator_byte_for_byte() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let generated = tmp.path().join("skill-small");
    let out = Command::new("python3")
        .arg("-I")
        .arg(full_skill_dir().join("small.py"))
        .arg(full_skill_dir())
        .arg(&generated)
        .output()
        .expect("python3 runs ui/skill/small.py");
    assert!(
        out.status.success(),
        "ui/skill/small.py failed:\n{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    let shipped = small_skill_dir();
    let gen_files: BTreeSet<PathBuf> = walk_files(&generated)
        .into_iter()
        .map(|p| p.strip_prefix(&generated).expect("rel").to_path_buf())
        .collect();
    let shipped_files: BTreeSet<PathBuf> = walk_files(&shipped)
        .into_iter()
        .map(|p| p.strip_prefix(&shipped).expect("rel").to_path_buf())
        .collect();
    assert_eq!(
        shipped_files, gen_files,
        "shipped small edition file set differs from ui/skill/small.py output"
    );
    assert_eq!(shipped_files.len(), 58, "small edition has 58 files");

    for rel in &gen_files {
        let expected = std::fs::read(generated.join(rel)).expect("read generated");
        let actual = std::fs::read(shipped.join(rel)).expect("read shipped");
        assert_eq!(
            actual,
            expected,
            "byte drift in assets/base/agents/skills/cf-ui/{}: regenerate with ui/skill/small.py",
            rel.display()
        );
    }
}

#[test]
fn cf_ui_small_edition_paths_use_codeflow_ui_look_and_exist() {
    let shipped = small_skill_dir();
    let look = ui_look_dir();
    let mut bare_hits = Vec::new();
    let mut doubled_hits = Vec::new();
    let mut referenced_look_paths = BTreeSet::new();

    for file in walk_files(&shipped)
        .into_iter()
        .chain(std::iter::once(pointer_skill_file()))
    {
        let text = read_text(&file);
        let rel = file
            .strip_prefix(repo_root())
            .expect("under repo")
            .display()
            .to_string();
        for (line_no, line) in bare_ui_look_lines(&text) {
            bare_hits.push(format!("{rel}:{line_no}: {line}"));
        }
        if text.contains(".codeflow/.codeflow/ui/look") {
            doubled_hits.push(rel.clone());
        }
        if file.extension().and_then(|e| e.to_str()) == Some("md") {
            referenced_look_paths.extend(extract_look_paths(&text));
        }
    }

    assert!(
        bare_hits.is_empty(),
        "small edition names `ui/look` without `.codeflow/` before it:\n  {}",
        bare_hits.join("\n  ")
    );
    assert!(
        doubled_hits.is_empty(),
        "doubled `.codeflow/.codeflow/ui/look` in:\n  {}",
        doubled_hits.join("\n  ")
    );
    assert!(
        !referenced_look_paths.is_empty(),
        "expected `.codeflow/ui/look/...` file references in small edition"
    );

    for look_rel in &referenced_look_paths {
        let target = look.join(look_rel.trim_end_matches('/'));
        assert!(
            target.exists(),
            "small edition names `.codeflow/ui/look/{look_rel}`, which does not exist in ui/look/"
        );
    }

    // Short agent pointer SKILL.md no longer carries the ui/look workaround sentence.
    let pointer = read_text(&pointer_skill_file());
    assert!(
        !pointer.contains("wherever the skill texts name `ui/look`"),
        "drop the obsolete ui/look explanation from assets/base/agents/cf-ui-SKILL.md"
    );
}

fn assert_installed_skill_paths_exist(installed_skill: &Path, installed_look: &Path) {
    let installed_skill_md = read_text(&installed_skill.join("SKILL.md"));
    let mut templates_checked = 0usize;
    let mut in_templates_table = false;
    for line in installed_skill_md.lines() {
        if line == "| The reader asks | Template |" {
            in_templates_table = true;
            continue;
        }
        if in_templates_table {
            if !line.starts_with('|') {
                in_templates_table = false;
                continue;
            }
            if let Some(cell) = line.split('|').nth(2) {
                let name = cell.trim().trim_matches('`');
                if name.chars().any(|c| c.is_ascii_alphanumeric()) && name != "Template" {
                    let extension = Path::new(name).extension();
                    let filename = if extension.is_some_and(|ext| {
                        ext.eq_ignore_ascii_case("txt") || ext.eq_ignore_ascii_case("html")
                    }) {
                        name.to_string()
                    } else {
                        format!("{name}.html")
                    };
                    assert!(
                        installed_skill.join("templates").join(&filename).is_file(),
                        "installed SKILL.md names missing template templates/{filename}"
                    );
                    templates_checked += 1;
                }
            }
        }
    }
    assert_eq!(
        templates_checked, 29,
        "expected all 29 templates in SKILL.md"
    );
    for script in ["new.py", "check.py", "bundle.py", "theme_css.py", "look.py"] {
        assert!(
            installed_skill.join("scripts").join(script).is_file(),
            "missing installed script scripts/{script}"
        );
    }
    for file in walk_files(installed_skill) {
        if file.extension().and_then(|e| e.to_str()) == Some("md") {
            let text = read_text(&file);
            for look_rel in extract_look_paths(&text) {
                assert!(
                    installed_look.join(look_rel.trim_end_matches('/')).exists(),
                    "installed {} names missing .codeflow/ui/look/{look_rel}",
                    file.display()
                );
            }
            let mut rest = text.as_str();
            while let Some((_, after_open)) = rest.split_once('`') {
                let Some((span, tail)) = after_open.split_once('`') else {
                    break;
                };
                rest = tail;
                if let Some(ref_name) = span.strip_prefix("references/") {
                    assert!(
                        installed_skill.join("references").join(ref_name).is_file(),
                        "installed {} names missing references/{ref_name}",
                        file.display()
                    );
                } else if Path::new(span)
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
                    && !span.contains('/')
                    && span != "SKILL.md"
                    && !span.contains(' ')
                {
                    assert!(
                        installed_skill.join("references").join(span).is_file(),
                        "installed {} names missing references/{span}",
                        file.display()
                    );
                }
            }
        }
    }
}

fn run_agent_finish_journey(repo: &Path, agent_label: &str, pointer_rel: &str) {
    let pointer_text = read_text(&repo.join(pointer_rel));
    for expected in [
        ".codeflow/ui/cf-ui/SKILL.md",
        ".codeflow/ui/cf-ui/scripts/new.py",
        ".codeflow/ui/cf-ui/scripts/check.py",
        ".codeflow/ui/cf-ui/scripts/bundle.py",
        ".codeflow/ui/look/",
    ] {
        assert!(
            pointer_text.contains(expected),
            "{pointer_rel} must point to {expected}"
        );
    }

    let page = repo.join(format!("pages/{agent_label}-status.html"));
    let new_out = Command::new("python3")
        .arg("-I")
        .arg(repo.join(".codeflow/ui/cf-ui/scripts/new.py"))
        .arg("status")
        .arg(&page)
        .output()
        .expect("python3 runs new.py");
    assert!(
        new_out.status.success(),
        "[{agent_label}] scripts/new.py failed:\n{}\n{}",
        String::from_utf8_lossy(&new_out.stdout),
        String::from_utf8_lossy(&new_out.stderr)
    );
    let filled = read_text(&page).replace("{{", "").replace("}}", "");
    std::fs::write(&page, &filled).expect("write filled page");

    let check_ok = Command::new("python3")
        .arg("-I")
        .arg(repo.join(".codeflow/ui/cf-ui/scripts/check.py"))
        .arg(&page)
        .output()
        .expect("python3 runs check.py");
    assert!(
        check_ok.status.success(),
        "[{agent_label}] scripts/check.py failed on generated page:\n{}\n{}",
        String::from_utf8_lossy(&check_ok.stdout),
        String::from_utf8_lossy(&check_ok.stderr)
    );

    let bundled = repo.join(format!("pages/{agent_label}-status-one-file.html"));
    let bundle_out = Command::new("python3")
        .arg("-I")
        .arg(repo.join(".codeflow/ui/cf-ui/scripts/bundle.py"))
        .arg(&page)
        .arg(&bundled)
        .output()
        .expect("python3 runs bundle.py");
    assert!(
        bundle_out.status.success(),
        "[{agent_label}] scripts/bundle.py failed:\n{}\n{}",
        String::from_utf8_lossy(&bundle_out.stdout),
        String::from_utf8_lossy(&bundle_out.stderr)
    );
    let check_bundled = Command::new("python3")
        .arg("-I")
        .arg(repo.join(".codeflow/ui/cf-ui/scripts/check.py"))
        .arg(&bundled)
        .output()
        .expect("python3 checks bundled page");
    assert!(
        check_bundled.status.success(),
        "[{agent_label}] scripts/check.py failed on bundled page:\n{}\n{}",
        String::from_utf8_lossy(&check_bundled.stdout),
        String::from_utf8_lossy(&check_bundled.stderr)
    );

    let bad_page = repo.join(format!("pages/{agent_label}-bad-colour.html"));
    let mutated = filled.replacen(
        "<main class=\"cfc-main\">",
        "<main class=\"cfc-main\" style=\"color:#111111\">",
        1,
    );
    std::fs::write(&bad_page, mutated).expect("write bad page");
    let check_bad = Command::new("python3")
        .arg("-I")
        .arg(repo.join(".codeflow/ui/cf-ui/scripts/check.py"))
        .arg(&bad_page)
        .output()
        .expect("python3 checks bad page");
    assert!(
        !check_bad.status.success(),
        "[{agent_label}] scripts/check.py must refuse a page with its own literal colour"
    );
    let stdout = String::from_utf8_lossy(&check_bad.stdout);
    assert!(
        stdout.contains("colour:"),
        "[{agent_label}] expected colour rule failure in check.py output:\n{stdout}"
    );
}

#[test]
fn cf_ui_scaffold_install_respects_ui_parts_and_keeps_no_skill_baselines() {
    let root = repo_root();
    let tmp_real = tempfile::tempdir().expect("tempdir");
    let repo_real = tmp_real.path().join("repo-real");
    seed_project(&repo_real, None);
    let real_source = DirSource::new(root.join("assets"));
    update(
        &real_source,
        &repo_real,
        &UpdateOptions {
            force: false,
            binary_version: "4.4.0".to_string(),
            diff_out: None,
        },
    )
    .expect("update without [ui] succeeds");

    for absent in [
        ".claude/skills/cf-ui",
        ".agents/skills/cf-ui",
        ".codeflow/ui/cf-ui",
        ".codeflow/ui/look",
    ] {
        assert!(
            !repo_real.join(absent).exists(),
            "{absent} must not install without [ui] parts"
        );
    }

    set_ui_toml(&repo_real, Some("[ui]\nparts = [\"skill\"]\n"));
    update(
        &real_source,
        &repo_real,
        &UpdateOptions {
            force: false,
            binary_version: "4.4.0".to_string(),
            diff_out: None,
        },
    )
    .expect("update with [ui] parts = [\"skill\"] succeeds");

    let pointer_bytes = std::fs::read(pointer_skill_file()).expect("read pointer SKILL.md");
    for agent_pointer in [
        ".claude/skills/cf-ui/SKILL.md",
        ".agents/skills/cf-ui/SKILL.md",
    ] {
        assert_eq!(
            std::fs::read(repo_real.join(agent_pointer)).expect("read installed pointer"),
            pointer_bytes,
            "{agent_pointer} must match assets/base/agents/cf-ui-SKILL.md"
        );
        assert_eq!(
            std::fs::read(repo_real.join(".codeflow/.baseline").join(agent_pointer))
                .expect("read pointer baseline"),
            pointer_bytes,
            "pointer {agent_pointer} must keep its baseline copy"
        );
    }

    let (skill_files, _) = tree_stats(&repo_real.join(".codeflow/ui/cf-ui"));
    let (look_files, _) = tree_stats(&repo_real.join(".codeflow/ui/look"));
    assert_eq!(
        skill_files, 58,
        "58 small-edition files under .codeflow/ui/cf-ui"
    );
    assert_eq!(
        look_files, 32,
        "32 shared look files under .codeflow/ui/look"
    );
    assert!(
        !repo_real.join(".codeflow/ui/board").exists()
            && !repo_real.join(".codeflow/ui/parts").exists(),
        "web-only module files must not install for [ui] parts = [\"skill\"]"
    );
    assert!(
        !repo_real.join(".codeflow/.baseline/.codeflow/ui").exists(),
        "no baseline copies may be written for merge = false cf-ui files"
    );
    for dir in [
        repo_real.join(".claude/skills/cf-ui"),
        repo_real.join(".agents/skills/cf-ui"),
        repo_real.join(".codeflow/ui/cf-ui"),
        repo_real.join(".codeflow/ui/look"),
    ] {
        assert_no_symlinks(&dir);
    }
}

#[test]
fn cf_ui_removing_skill_while_web_stays_keeps_the_look() {
    let root = repo_root();
    let assets = DirSource::new(root.join("assets"));
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo = tmp.path().join("repo-keep-look");
    seed_project(&repo, Some("[ui]\nparts = [\"skill\", \"web\"]\n"));
    let opts = UpdateOptions {
        force: false,
        binary_version: "4.4.0".to_string(),
        diff_out: None,
    };

    update(&assets, &repo, &opts).expect("install skill + web succeeds");
    assert_eq!(tree_stats(&repo.join(".codeflow/ui/cf-ui")).0, 58);
    assert_eq!(tree_stats(&repo.join(".codeflow/ui/look")).0, 32);
    assert!(repo.join(".claude/skills/cf-ui/SKILL.md").is_file());
    assert!(repo.join(".agents/skills/cf-ui/SKILL.md").is_file());
    assert!(repo.join(".codeflow/ui/board/index.ts").is_file());

    // Remove "skill" while "web" stays: skill files leave, shared look and web files remain.
    set_ui_toml(&repo, Some("[ui]\nparts = [\"web\"]\n"));
    let report = update(&assets, &repo, &opts).expect("prune skill while keeping web succeeds");
    assert!(!report.has_conflicts(), "{report}");

    for gone in [
        ".claude/skills/cf-ui/SKILL.md",
        ".agents/skills/cf-ui/SKILL.md",
        ".codeflow/ui/cf-ui/SKILL.md",
        ".codeflow/ui/cf-ui/scripts/look.py",
    ] {
        assert!(
            !repo.join(gone).exists(),
            "{gone} must be removed when skill part is dropped"
        );
    }
    assert!(
        !repo.join(".codeflow/ui/cf-ui").exists(),
        ".codeflow/ui/cf-ui directory must be removed when skill part is dropped"
    );
    assert_eq!(
        tree_stats(&repo.join(".codeflow/ui/look")).0,
        32,
        "all 32 look files must stay while web remains"
    );
    assert!(repo.join(".codeflow/ui/look/cf-ui.css").is_file());
    assert!(repo
        .join(".codeflow/ui/look/fonts/geist-latin-wght-normal.woff2")
        .is_file());
    assert!(repo.join(".codeflow/ui/board/index.ts").is_file());

    let installed = InstalledManifest::load_or_default(&repo, "4.4.0").expect("manifest loads");
    assert!(
        installed
            .files
            .keys()
            .all(|dest| !dest.starts_with(".codeflow/ui/cf-ui/")
                && !dest.ends_with("/cf-ui/SKILL.md")),
        "skill records must be pruned from manifest"
    );
    assert!(installed.files.contains_key(".codeflow/ui/look/cf-ui.css"));
}

#[test]
fn cf_ui_removing_skill_and_web_removes_the_look() {
    let root = repo_root();
    let assets = DirSource::new(root.join("assets"));
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo = tmp.path().join("repo-remove-all");
    seed_project(&repo, Some("[ui]\nparts = [\"skill\", \"web\"]\n"));
    let opts = UpdateOptions {
        force: false,
        binary_version: "4.4.0".to_string(),
        diff_out: None,
    };

    update(&assets, &repo, &opts).expect("install skill + web succeeds");
    assert_eq!(tree_stats(&repo.join(".codeflow/ui/cf-ui")).0, 58);
    assert_eq!(tree_stats(&repo.join(".codeflow/ui/look")).0, 32);

    // Remove both "skill" and "web": skill, shared look, and web files all leave.
    set_ui_toml(&repo, None);
    let report = update(&assets, &repo, &opts).expect("prune skill + web succeeds");
    assert!(!report.has_conflicts(), "{report}");

    for gone in [
        ".claude/skills/cf-ui/SKILL.md",
        ".agents/skills/cf-ui/SKILL.md",
        ".codeflow/ui/cf-ui",
        ".codeflow/ui/look",
        ".codeflow/ui/board",
        ".codeflow/ui/parts",
        ".codeflow/ui/MANIFEST.json",
    ] {
        assert!(
            !repo.join(gone).exists(),
            "{gone} must be removed when both skill and web are dropped"
        );
    }

    let installed = InstalledManifest::load_or_default(&repo, "4.4.0").expect("manifest loads");
    assert!(
        installed
            .files
            .keys()
            .all(|dest| !dest.starts_with(".codeflow/ui/") && !dest.ends_with("/cf-ui/SKILL.md")),
        "no cf-ui records may remain after dropping both skill and web"
    );
}

#[test]
fn cf_ui_scaffold_install_and_finish_test() {
    let root = repo_root();
    let tmp_full = tempfile::tempdir().expect("tempdir");
    let repo = tmp_full.path().join("repo-full");
    seed_project(&repo, Some("[ui]\nparts = [\"skill\"]\n"));
    let real_source = DirSource::new(root.join("assets"));
    update(
        &real_source,
        &repo,
        &UpdateOptions {
            force: false,
            binary_version: "4.4.0".to_string(),
            diff_out: None,
        },
    )
    .expect("update with skill + look succeeds");

    let installed_skill = repo.join(".codeflow/ui/cf-ui");
    let installed_look = repo.join(".codeflow/ui/look");
    let (skill_files, skill_bytes) = tree_stats(&installed_skill);
    let (look_files, look_bytes) = tree_stats(&installed_look);
    assert_eq!(
        skill_files, 58,
        "58 small-edition files under .codeflow/ui/cf-ui"
    );
    assert_eq!(look_files, 32, "32 look files under .codeflow/ui/look");
    assert!(
        !repo.join(".codeflow/.baseline/.codeflow/ui").exists(),
        "no baseline copies under .codeflow/.baseline/.codeflow/ui"
    );
    assert_no_symlinks(&installed_look);

    let manifest_state =
        InstalledManifest::load_or_default(&repo, "4.4.0").expect("installed manifest loads");
    for rel in [
        ".claude/skills/cf-ui/SKILL.md",
        ".agents/skills/cf-ui/SKILL.md",
        ".codeflow/ui/cf-ui/SKILL.md",
        ".codeflow/ui/cf-ui/scripts/look.py",
        ".codeflow/ui/look/cf-ui.css",
        ".codeflow/ui/look/fonts/geist-latin-wght-normal.woff2",
        ".codeflow/ui/look/licences/geist.txt",
    ] {
        let record = manifest_state
            .files
            .get(rel)
            .unwrap_or_else(|| panic!("missing installed manifest record for {rel}"));
        let disk = std::fs::read(repo.join(rel)).expect("read installed file");
        assert_eq!(sha256_hex(&disk), record.sha256, "hash mismatch for {rel}");
    }

    let pointer_len = u64::try_from(
        std::fs::read(pointer_skill_file())
            .expect("read pointer SKILL.md")
            .len(),
    )
    .expect("pointer length fits u64");
    let pointer_total_bytes = pointer_len * 2;
    let baseline_bytes = pointer_total_bytes;
    eprintln!(
        "installed cf-ui sizes (skill part): pointers=2 ({pointer_total_bytes} B), \
         baselines=2 ({baseline_bytes} B), skill={skill_files} ({skill_bytes} B), \
         look={look_files} ({look_bytes} B), total_files={}, total_bytes={}",
        2 + skill_files + look_files + 2,
        pointer_total_bytes + baseline_bytes + skill_bytes + look_bytes
    );

    assert!(
        !installed_skill.join("look.txt").exists(),
        "no look.txt is present"
    );

    // scripts/look.py walks up from .codeflow/ui/cf-ui/scripts/ and finds .codeflow/ui/look.
    let probe = Command::new("python3")
        .arg("-I")
        .arg("-c")
        .arg("import sys; sys.path.insert(0, sys.argv[1]); import look; print(look.folder())")
        .arg(installed_skill.join("scripts"))
        .output()
        .expect("python3 runs scripts/look.py");
    assert!(
        probe.status.success(),
        "scripts/look.py failed:\n{}\n{}",
        String::from_utf8_lossy(&probe.stdout),
        String::from_utf8_lossy(&probe.stderr)
    );
    let found = PathBuf::from(String::from_utf8_lossy(&probe.stdout).trim())
        .canonicalize()
        .expect("resolved look dir");
    assert_eq!(
        found,
        installed_look.canonicalize().expect("canonical look dir"),
        "scripts/look.py must find .codeflow/ui/look without look.txt"
    );

    assert_installed_skill_paths_exist(&installed_skill, &installed_look);
    for (agent_label, pointer_rel) in [
        ("claude", ".claude/skills/cf-ui/SKILL.md"),
        ("agents", ".agents/skills/cf-ui/SKILL.md"),
    ] {
        run_agent_finish_journey(&repo, agent_label, pointer_rel);
    }
}

/// Windows gives piped Python output the code page cp1252, which has no check
/// mark. `PYTHONIOENCODING` stands in for it here, so the scripts run without
/// `-I`, which would ignore the variable.
#[test]
fn cf_ui_scripts_print_into_a_pipe_that_is_not_utf8() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let skill = tmp.path().join(".codeflow/ui/cf-ui");
    let look = tmp.path().join(".codeflow/ui/look");
    copy_tree(&small_skill_dir(), &skill);
    copy_tree(&ui_look_dir(), &look);
    let scripts = skill.join("scripts");
    let page = tmp.path().join("page.html");
    let one_file = tmp.path().join("one-file.html");
    let css = tmp.path().join("theme.css");
    let theme = look.join("themes/clear.json");

    // `check.py` refuses the new page, because its slots are still open.
    let runs: [(PathBuf, Vec<&std::ffi::OsStr>, i32, &str); 5] = [
        (
            scripts.join("new.py"),
            vec!["status".as_ref(), page.as_ref()],
            0,
            "✓",
        ),
        (scripts.join("check.py"), vec![page.as_ref()], 1, "✕"),
        (
            scripts.join("bundle.py"),
            vec![page.as_ref(), one_file.as_ref()],
            0,
            "✓",
        ),
        (
            scripts.join("theme_css.py"),
            vec![theme.as_ref(), "--out".as_ref(), css.as_ref()],
            0,
            "✓",
        ),
        (
            full_skill_dir().join("scripts/test_check.py"),
            Vec::new(),
            0,
            "✓",
        ),
    ];
    for (script, args, code, sign) in runs {
        let out = Command::new("python3")
            .arg("-B")
            .arg(&script)
            .args(args)
            .env("PYTHONIOENCODING", "cp1252")
            .output()
            .expect("python3 runs a cf-ui script");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert_eq!(
            out.status.code(),
            Some(code),
            "{} under cp1252:\n{stdout}\n{}",
            script.display(),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            stdout.contains(sign),
            "{} must print {sign} as UTF-8:\n{stdout}",
            script.display()
        );
    }
}

#[test]
fn cf_ui_full_source_checks_licences_and_public_themes_pass() {
    let full = full_skill_dir();

    // 1. Full source test_check.py passes.
    let test_check = Command::new("python3")
        .arg("-I")
        .arg(full.join("scripts/test_check.py"))
        .output()
        .expect("python3 runs ui/skill/scripts/test_check.py");
    assert!(
        test_check.status.success(),
        "ui/skill/scripts/test_check.py failed:\n{}\n{}",
        String::from_utf8_lossy(&test_check.stdout),
        String::from_utf8_lossy(&test_check.stderr)
    );

    // 2. All HTML examples in ui/skill/examples/ pass check.py.
    let examples: Vec<PathBuf> = walk_files(&full.join("examples"))
        .into_iter()
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("html"))
        .collect();
    assert!(
        !examples.is_empty(),
        "expected HTML examples in ui/skill/examples/"
    );
    let check_examples = Command::new("python3")
        .arg("-I")
        .arg(full.join("scripts/check.py"))
        .args(&examples)
        .output()
        .expect("python3 checks ui/skill/examples/*.html");
    assert!(
        check_examples.status.success(),
        "ui/skill/scripts/check.py failed on examples:\n{}\n{}",
        String::from_utf8_lossy(&check_examples.stdout),
        String::from_utf8_lossy(&check_examples.stderr)
    );

    // 3. Licence files travel with fonts and icons in both ui/skill/assets/ and ui/look/.
    for dir in [full.join("assets"), ui_look_dir()] {
        for licence in [
            "licences/geist.txt",
            "licences/geist-mono.txt",
            "licences/source-serif-4.txt",
            "licences/lucide-icons.txt",
        ] {
            let path = dir.join(licence);
            assert!(
                path.is_file(),
                "missing licence {} in {}",
                licence,
                dir.display()
            );
            assert!(
                std::fs::metadata(&path).expect("licence metadata").len() > 200,
                "licence {} is unexpectedly empty",
                path.display()
            );
        }

        // Only the five public themes exist.
        let theme_files: Vec<String> = walk_files(&dir.join("themes"))
            .into_iter()
            .map(|p| {
                p.file_stem()
                    .expect("theme file stem")
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        let expected: Vec<String> = PUBLIC_THEMES.iter().map(ToString::to_string).collect();
        assert_eq!(
            theme_files,
            expected,
            "themes in {} must be exactly the five public themes",
            dir.display()
        );

        let manifest: serde_json::Value =
            serde_json::from_str(&read_text(&dir.join("MANIFEST.json")))
                .expect("MANIFEST.json parses");
        let files = manifest["files"]
            .as_object()
            .expect("MANIFEST.json has files map");
        for (rel, expected_hash) in files {
            let bytes = std::fs::read(dir.join(rel))
                .unwrap_or_else(|e| panic!("unreadable {}/{rel}: {e}", dir.display()));
            assert_eq!(
                sha256_hex(&bytes),
                expected_hash.as_str().expect("hash string"),
                "MANIFEST SHA-256 mismatch for {}/{rel}",
                dir.display()
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Look comparison: ui/skill/assets/ vs ui/look/
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
struct LookDiff {
    theme: String,
    name: String,
    skill_value: String,
    ui_value: String,
}

impl std::fmt::Display for LookDiff {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "theme={} name={} skill={:?} ui/look={:?}",
            self.theme, self.name, self.skill_value, self.ui_value
        )
    }
}

fn strip_css_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some((before, after_open)) = rest.split_once("/*") {
        out.push_str(before);
        if let Some((_, after_close)) = after_open.split_once("*/") {
            rest = after_close;
        } else {
            return out;
        }
    }
    out.push_str(rest);
    out
}

fn norm_css(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn parse_top_level_rules(css: &str) -> Vec<(String, String)> {
    let clean = strip_css_comments(css);
    let bytes = clean.as_bytes();
    let mut rules = Vec::new();
    let mut i = 0;
    let mut sel_start = 0;
    while i < bytes.len() {
        if bytes[i] == b'{' {
            let selector = norm_css(&clean[sel_start..i]);
            let body_start = i + 1;
            let mut depth = 1usize;
            i += 1;
            while i < bytes.len() && depth > 0 {
                if bytes[i] == b'{' {
                    depth += 1;
                } else if bytes[i] == b'}' {
                    depth -= 1;
                }
                i += 1;
            }
            let body = clean[body_start..i.saturating_sub(1)].to_string();
            if !selector.starts_with('@') {
                rules.push((selector, body));
            }
            sel_start = i;
        } else {
            i += 1;
        }
    }
    rules
}

fn parse_declarations(body: &str) -> Vec<(String, String)> {
    body.split(';')
        .filter_map(|decl| {
            let (k, v) = decl.split_once(':')?;
            let key = k.trim();
            let val = norm_css(v);
            (!key.is_empty() && !val.is_empty()).then(|| (key.to_string(), val))
        })
        .collect()
}

fn resolve_css_value(raw: &str, vars: &BTreeMap<String, String>) -> String {
    let mut current = norm_css(raw);
    for _ in 0..8 {
        let mut next = String::with_capacity(current.len());
        let mut rest = current.as_str();
        let mut changed = false;
        while let Some((before, after)) = rest.split_once("var(") {
            next.push_str(before);
            let Some((inner, tail)) = after.split_once(')') else {
                next.push_str("var(");
                next.push_str(after);
                rest = "";
                break;
            };
            let var_name = inner.split(',').next().unwrap_or("").trim();
            if let Some(resolved) = vars.get(var_name) {
                next.push_str(resolved);
                changed = true;
            } else {
                next.push_str("var(");
                next.push_str(inner);
                next.push(')');
            }
            rest = tail;
        }
        next.push_str(rest);
        current = norm_css(&next);
        if !changed {
            break;
        }
    }
    simplify_px_calc(&current)
}

fn simplify_px_calc(value: &str) -> String {
    let Some(inner) = value
        .strip_prefix("calc(")
        .and_then(|s| s.strip_suffix(')'))
    else {
        return value.to_string();
    };
    let parts: Vec<&str> = inner.split_whitespace().collect();
    if parts.len() == 3 && parts[1] == "+" {
        if let (Some(a), Some(b)) = (
            parts[0]
                .strip_suffix("px")
                .and_then(|n| n.parse::<i64>().ok()),
            parts[2]
                .strip_suffix("px")
                .and_then(|n| n.parse::<i64>().ok()),
        ) {
            return format!("{}px", a + b);
        }
    }
    value.to_string()
}

fn collect_scale_and_parts(dir: &Path) -> (BTreeMap<String, String>, Vec<(String, String)>) {
    let mut vars = BTreeMap::new();
    let mut rules = Vec::new();
    for file in ["scale.css", "parts.css"] {
        let path = dir.join(file);
        if path.is_file() {
            let parsed = parse_top_level_rules(&read_text(&path));
            for (sel, body) in &parsed {
                if sel == "[data-cf-theme]" || sel == ":root, [data-cf-theme]" {
                    for (k, v) in parse_declarations(body) {
                        if k.starts_with("--cf-") {
                            vars.insert(k, v);
                        }
                    }
                }
            }
            rules.extend(parsed);
        }
    }
    (vars, rules)
}

fn extract_weight_and_space_tokens(
    base_vars: &BTreeMap<String, String>,
    parts_rules: &[(String, String)],
    out: &mut BTreeMap<String, String>,
) {
    for token in ["--cf-w-name", "--cf-w-label"] {
        if let Some(val) = base_vars.get(token) {
            out.insert(format!("weight.{token}"), resolve_css_value(val, base_vars));
        }
    }
    for token in ["--cf-row", "--cf-pad", "--cf-gap"] {
        if let Some(val) = base_vars.get(token) {
            out.insert(format!("space.{token}"), resolve_css_value(val, base_vars));
        }
    }
    for (sel, body) in parts_rules {
        if sel == ".cfc-bar b" {
            for (k, v) in parse_declarations(body) {
                if k == "font-weight" {
                    out.insert(
                        "weight.heading".to_string(),
                        resolve_css_value(&v, base_vars),
                    );
                }
            }
        } else if sel == ".cfc-item b" {
            for (k, v) in parse_declarations(body) {
                if k == "font-weight" {
                    out.insert("weight.label".to_string(), resolve_css_value(&v, base_vars));
                }
            }
        } else if sel.contains("data-cf-density=\"compact\"") {
            for (k, v) in parse_declarations(body) {
                if matches!(k.as_str(), "--cf-row" | "--cf-pad" | "--cf-gap") {
                    out.insert(
                        format!("space.compact.{k}"),
                        resolve_css_value(&v, base_vars),
                    );
                }
            }
        } else if sel.contains("data-cf-density=\"spacious\"") {
            for (k, v) in parse_declarations(body) {
                if matches!(k.as_str(), "--cf-row" | "--cf-pad" | "--cf-gap") {
                    out.insert(
                        format!("space.spacious.{k}"),
                        resolve_css_value(&v, base_vars),
                    );
                }
            }
        } else if sel == ".cfc-stack" {
            for (k, v) in parse_declarations(body) {
                if k == "gap" {
                    out.insert(
                        "space.stack-gap".to_string(),
                        resolve_css_value(&v, base_vars),
                    );
                }
            }
        } else if sel == ".cfc-card[data-pad]" {
            for (k, v) in parse_declarations(body) {
                if k == "gap" {
                    out.insert(
                        "space.card-gap".to_string(),
                        resolve_css_value(&v, base_vars),
                    );
                }
            }
        }
    }
}

fn extract_shadow_tokens(
    dir: &Path,
    base_vars: &BTreeMap<String, String>,
    out: &mut BTreeMap<String, String>,
) {
    if let Some(val) = base_vars.get("--cf-chosen-shadow") {
        out.insert(
            "shadow.light.--cf-chosen-shadow".to_string(),
            resolve_css_value(val, base_vars),
        );
    }
    let shadow_alias_vars: BTreeMap<String, String> = base_vars
        .iter()
        .filter(|(vk, _)| vk.starts_with("--cf-shadow-x-") || vk.starts_with("--cf-mix-"))
        .map(|(vk, vv)| (vk.clone(), vv.clone()))
        .collect();
    let depth_rules = parse_top_level_rules(&read_text(&dir.join("depth.css")));
    for (sel, body) in &depth_rules {
        let side = if sel == "[data-cf-theme]" {
            Some("light")
        } else if sel == "[data-cf-theme=\"dark\"]" {
            Some("dark")
        } else {
            None
        };
        let Some(side) = side else {
            continue;
        };
        for (k, v) in parse_declarations(body) {
            if k == "--cf-shade" || k.starts_with("--cf-shade-") || k.starts_with("--cf-shadow-") {
                out.insert(
                    format!("shadow.{side}.{k}"),
                    resolve_css_value(&v, &shadow_alias_vars),
                );
            }
        }
    }
}

fn extract_shared_tokens(dir: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let (base_vars, parts_rules) = collect_scale_and_parts(dir);
    extract_weight_and_space_tokens(&base_vars, &parts_rules, &mut out);
    extract_shadow_tokens(dir, &base_vars, &mut out);
    out
}

fn compare_look_trees(skill_assets: &Path, ui_look: &Path) -> Vec<LookDiff> {
    let mut diffs = Vec::new();

    for theme in PUBLIC_THEMES {
        let skill_json: serde_json::Value = serde_json::from_str(&read_text(
            &skill_assets.join(format!("themes/{theme}.json")),
        ))
        .unwrap_or_else(|e| panic!("skill themes/{theme}.json invalid JSON: {e}"));
        let ui_json: serde_json::Value =
            serde_json::from_str(&read_text(&ui_look.join(format!("themes/{theme}.json"))))
                .unwrap_or_else(|e| panic!("ui/look themes/{theme}.json invalid JSON: {e}"));

        for side in ["light", "dark"] {
            let skill_map = skill_json[side]
                .as_object()
                .unwrap_or_else(|| panic!("skill {theme}.{side} missing"));
            let ui_map = ui_json[side]
                .as_object()
                .unwrap_or_else(|| panic!("ui/look {theme}.{side} missing"));
            let keys: BTreeSet<&String> = skill_map.keys().chain(ui_map.keys()).collect();
            for key in keys {
                let sv = skill_map
                    .get(key)
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("<missing>");
                let uv = ui_map
                    .get(key)
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("<missing>");
                if sv != uv {
                    diffs.push(LookDiff {
                        theme: theme.to_string(),
                        name: format!("{side}.{key}"),
                        skill_value: sv.to_string(),
                        ui_value: uv.to_string(),
                    });
                }
            }
        }
    }

    let skill_tokens = extract_shared_tokens(skill_assets);
    let ui_tokens = extract_shared_tokens(ui_look);
    let keys: BTreeSet<&String> = skill_tokens.keys().chain(ui_tokens.keys()).collect();
    for key in keys {
        let sv = skill_tokens.get(key).map_or("<missing>", String::as_str);
        let uv = ui_tokens.get(key).map_or("<missing>", String::as_str);
        if sv != uv {
            diffs.push(LookDiff {
                theme: "all".to_string(),
                name: key.clone(),
                skill_value: sv.to_string(),
                ui_value: uv.to_string(),
            });
        }
    }

    diffs
}

#[test]
fn cf_ui_comparison_catches_one_changed_value() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let left = tmp.path().join("skill-assets");
    let right = tmp.path().join("ui-look");
    let src = full_skill_dir().join("assets");
    copy_tree(&src, &left);
    copy_tree(&src, &right);

    assert_eq!(
        compare_look_trees(&left, &right),
        Vec::new(),
        "identical look trees must produce zero diffs"
    );

    // 1. Mutate one light theme colour in Clear.
    let clear_path = right.join("themes/clear.json");
    let original_clear = read_text(&clear_path);
    std::fs::write(
        &clear_path,
        original_clear.replacen("#2a6d89", "#000000", 1),
    )
    .expect("mutate clear.json");
    let diffs = compare_look_trees(&left, &right);
    assert_eq!(diffs.len(), 1, "expected exactly one diff: {diffs:?}");
    let rendered = diffs[0].to_string();
    assert!(rendered.contains("theme=clear"), "{rendered}");
    assert!(rendered.contains("name=light.accent"), "{rendered}");
    assert!(rendered.contains("#2a6d89"), "{rendered}");
    assert!(rendered.contains("#000000"), "{rendered}");
    std::fs::write(&clear_path, &original_clear).expect("restore clear.json");

    // 2. Mutate one weight and one space in parts.css.
    let parts_path = right.join("parts.css");
    let original_parts = read_text(&parts_path);
    let mutated_parts = original_parts
        .replacen("--cf-w-name: 500;", "--cf-w-name: 600;", 1)
        .replacen("--cf-gap: 14px;", "--cf-gap: 16px;", 1);
    std::fs::write(&parts_path, mutated_parts).expect("mutate parts.css");
    let diffs = compare_look_trees(&left, &right);
    assert!(
        diffs.iter().any(|d| d.name == "weight.--cf-w-name"
            && d.skill_value == "500"
            && d.ui_value == "600"),
        "expected weight diff in {diffs:?}"
    );
    assert!(
        diffs
            .iter()
            .any(|d| d.name == "space.--cf-gap" && d.skill_value == "14px" && d.ui_value == "16px"),
        "expected space diff in {diffs:?}"
    );
    std::fs::write(&parts_path, &original_parts).expect("restore parts.css");

    // 3. Mutate one shadow value in depth.css.
    let depth_path = right.join("depth.css");
    let original_depth = read_text(&depth_path);
    std::fs::write(
        &depth_path,
        original_depth.replacen(
            "--cf-shade-1: color-mix(in srgb, var(--cf-shade) 4%, transparent);",
            "--cf-shade-1: color-mix(in srgb, var(--cf-shade) 9%, transparent);",
            1,
        ),
    )
    .expect("mutate depth.css");
    let diffs = compare_look_trees(&left, &right);
    assert_eq!(diffs.len(), 1, "expected one shadow diff: {diffs:?}");
    assert_eq!(diffs[0].name, "shadow.light.--cf-shade-1");
    assert!(diffs[0].skill_value.contains("4%"));
    assert!(diffs[0].ui_value.contains("9%"));
}

#[test]
fn cf_ui_skill_matches_ui_look() {
    let diffs = compare_look_trees(&full_skill_dir().join("assets"), &ui_look_dir());
    assert!(
        diffs.is_empty(),
        "ui/skill/assets and ui/look differ in {} place(s):\n  {}",
        diffs.len(),
        diffs
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n  ")
    );
}
