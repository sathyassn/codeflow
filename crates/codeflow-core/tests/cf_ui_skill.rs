//! Verification for the shipped `cf-ui` skill (TSK-1841):
//! - `assets/base/agents/skills/cf-ui/` matches `ui/skill/small.py` output byte for byte;
//! - `scripts/look.py` walks up from `.codeflow/ui/cf-ui/` and finds `.codeflow/ui/look/`
//!   without a `look.txt`, and `new.py` + `check.py` + `bundle.py` work (and refuse a page
//!   with its own literal colour);
//! - `ui/skill/scripts/test_check.py` and `ui/skill/examples/*.html` pass from `ui/skill/`;
//! - licences travel with fonts and icons, and only the five public themes ship;
//! - the look comparison checks all five themes' light and dark values, weights, spaces
//!   and shadows between `ui/skill/assets/` and `ui/look/`, failing with theme, name and
//!   both values when any differ.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use codeflow_core::scaffold::sha256_hex;

const PUBLIC_THEMES: [&str; 5] = ["almanac", "clear", "console", "ember", "mulberry"];

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root resolves")
}

fn full_skill_dir() -> PathBuf {
    repo_root().join("ui/skill")
}

fn small_skill_dir() -> PathBuf {
    repo_root().join("assets/base/agents/skills/cf-ui")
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
fn cf_ui_look_py_finds_codeflow_ui_look_without_look_txt() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo = tmp.path().join("sample-repo");
    std::fs::create_dir_all(repo.join(".git")).expect("git dir marker");
    let installed_skill = repo.join(".codeflow/ui/cf-ui");
    let installed_look = repo.join(".codeflow/ui/look");
    copy_tree(&small_skill_dir(), &installed_skill);
    copy_tree(&ui_look_dir(), &installed_look);
    assert!(
        !installed_skill.join("look.txt").exists(),
        "no look.txt is present"
    );

    // 1. scripts/look.py walks up and resolves .codeflow/ui/look without look.txt.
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

    // 2. Start a page from a template with scripts/new.py, fill slots, pass check.py & bundle.py.
    let page = repo.join("pages/status.html");
    let new_out = Command::new("python3")
        .arg("-I")
        .arg(installed_skill.join("scripts/new.py"))
        .arg("status")
        .arg(&page)
        .output()
        .expect("python3 runs new.py");
    assert!(
        new_out.status.success(),
        "scripts/new.py failed:\n{}\n{}",
        String::from_utf8_lossy(&new_out.stdout),
        String::from_utf8_lossy(&new_out.stderr)
    );
    let filled = read_text(&page).replace("{{", "").replace("}}", "");
    std::fs::write(&page, &filled).expect("write filled page");

    let check_ok = Command::new("python3")
        .arg("-I")
        .arg(installed_skill.join("scripts/check.py"))
        .arg(&page)
        .output()
        .expect("python3 runs check.py");
    assert!(
        check_ok.status.success(),
        "scripts/check.py failed on generated page:\n{}\n{}",
        String::from_utf8_lossy(&check_ok.stdout),
        String::from_utf8_lossy(&check_ok.stderr)
    );

    let bundled = repo.join("pages/status-one-file.html");
    let bundle_out = Command::new("python3")
        .arg("-I")
        .arg(installed_skill.join("scripts/bundle.py"))
        .arg(&page)
        .arg(&bundled)
        .output()
        .expect("python3 runs bundle.py");
    assert!(
        bundle_out.status.success(),
        "scripts/bundle.py failed:\n{}\n{}",
        String::from_utf8_lossy(&bundle_out.stdout),
        String::from_utf8_lossy(&bundle_out.stderr)
    );
    let check_bundled = Command::new("python3")
        .arg("-I")
        .arg(installed_skill.join("scripts/check.py"))
        .arg(&bundled)
        .output()
        .expect("python3 checks bundled page");
    assert!(
        check_bundled.status.success(),
        "scripts/check.py failed on bundled page:\n{}\n{}",
        String::from_utf8_lossy(&check_bundled.stdout),
        String::from_utf8_lossy(&check_bundled.stderr)
    );

    // 3. A page with a literal colour of its own is refused by check.py.
    let bad_page = repo.join("pages/bad-colour.html");
    let mutated = filled.replacen("<main class=\"cfc-main\">", "<main class=\"cfc-main\" style=\"color:#111111\">", 1);
    std::fs::write(&bad_page, mutated).expect("write bad page");
    let check_bad = Command::new("python3")
        .arg("-I")
        .arg(installed_skill.join("scripts/check.py"))
        .arg(&bad_page)
        .output()
        .expect("python3 checks bad page");
    assert!(
        !check_bad.status.success(),
        "scripts/check.py must refuse a page with its own literal colour"
    );
    let stdout = String::from_utf8_lossy(&check_bad.stdout);
    assert!(
        stdout.contains("colour:"),
        "expected colour rule failure in check.py output:\n{stdout}"
    );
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
    assert!(!examples.is_empty(), "expected HTML examples in ui/skill/examples/");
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

fn extract_shared_tokens(dir: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let (base_vars, parts_rules) = collect_scale_and_parts(dir);

    for token in ["--cf-w-name", "--cf-w-label"] {
        if let Some(val) = base_vars.get(token) {
            out.insert(format!("weight.{token}"), resolve_css_value(val, &base_vars));
        }
    }
    for (sel, body) in &parts_rules {
        if sel == ".cfc-bar b" {
            for (k, v) in parse_declarations(body) {
                if k == "font-weight" {
                    out.insert(
                        "weight.heading".to_string(),
                        resolve_css_value(&v, &base_vars),
                    );
                }
            }
        } else if sel == ".cfc-item b" {
            for (k, v) in parse_declarations(body) {
                if k == "font-weight" {
                    out.insert(
                        "weight.label".to_string(),
                        resolve_css_value(&v, &base_vars),
                    );
                }
            }
        }
    }

    for token in ["--cf-row", "--cf-pad", "--cf-gap"] {
        if let Some(val) = base_vars.get(token) {
            out.insert(format!("space.{token}"), resolve_css_value(val, &base_vars));
        }
    }
    for (sel, body) in &parts_rules {
        if sel.contains("data-cf-density=\"compact\"") {
            for (k, v) in parse_declarations(body) {
                if matches!(k.as_str(), "--cf-row" | "--cf-pad" | "--cf-gap") {
                    out.insert(
                        format!("space.compact.{k}"),
                        resolve_css_value(&v, &base_vars),
                    );
                }
            }
        } else if sel.contains("data-cf-density=\"spacious\"") {
            for (k, v) in parse_declarations(body) {
                if matches!(k.as_str(), "--cf-row" | "--cf-pad" | "--cf-gap") {
                    out.insert(
                        format!("space.spacious.{k}"),
                        resolve_css_value(&v, &base_vars),
                    );
                }
            }
        } else if sel == ".cfc-stack" {
            for (k, v) in parse_declarations(body) {
                if k == "gap" {
                    out.insert(
                        "space.stack-gap".to_string(),
                        resolve_css_value(&v, &base_vars),
                    );
                }
            }
        } else if sel == ".cfc-card[data-pad]" {
            for (k, v) in parse_declarations(body) {
                if k == "gap" {
                    out.insert(
                        "space.card-gap".to_string(),
                        resolve_css_value(&v, &base_vars),
                    );
                }
            }
        }
    }

    if let Some(val) = base_vars.get("--cf-chosen-shadow") {
        out.insert(
            "shadow.light.--cf-chosen-shadow".to_string(),
            resolve_css_value(val, &base_vars),
        );
    }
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
                let mut shadow_alias_vars = BTreeMap::new();
                for (vk, vv) in &base_vars {
                    if vk.starts_with("--cf-shadow-x-") || vk.starts_with("--cf-mix-") {
                        shadow_alias_vars.insert(vk.clone(), vv.clone());
                    }
                }
                out.insert(
                    format!("shadow.{side}.{k}"),
                    resolve_css_value(&v, &shadow_alias_vars),
                );
            }
        }
    }
    out
}

fn compare_look_trees(skill_assets: &Path, ui_look: &Path) -> Vec<LookDiff> {
    let mut diffs = Vec::new();

    for theme in PUBLIC_THEMES {
        let skill_json: serde_json::Value =
            serde_json::from_str(&read_text(&skill_assets.join(format!("themes/{theme}.json"))))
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
    std::fs::write(&clear_path, original_clear.replacen("#2a6d89", "#000000", 1))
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
        diffs.iter().any(|d| d.name == "space.--cf-gap"
            && d.skill_value == "14px"
            && d.ui_value == "16px"),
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
