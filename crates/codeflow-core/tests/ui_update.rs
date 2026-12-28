//! Finish tests for `codeflow update` shipping the shared design module `cf-ui`
//! (TSK-1842): part selection via `[ui] parts`, unknown part refusal, removing
//! parts, keeping local edits, binary font survival without 3-way merge,
//! interrupted update recovery, checksum parity with `ui/MANIFEST.json`, and
//! upgrading a repository initialized at 4.3.0.

use std::path::{Path, PathBuf};

use codeflow_core::scaffold::state::{InstalledManifest, ProjectState};
use codeflow_core::scaffold::update::plan;
use codeflow_core::scaffold::{sha256_hex, update, Action, DirSource, Tier, UpdateOptions};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root resolves")
}

/// Real font bytes from `ui/look/fonts/geist-latin-wght-normal.woff2`.
fn real_font_bytes() -> Vec<u8> {
    let bytes = std::fs::read(repo_root().join("ui/look/fonts/geist-latin-wght-normal.woff2"))
        .expect("real woff2 font exists in ui/");
    assert!(
        std::str::from_utf8(&bytes).is_err(),
        "test fixture font must be non-UTF-8 binary"
    );
    bytes
}

const FIXTURE_SKILL_DEST: &str = ".claude/skills/cf-ui/SKILL.md";
const FIXTURE_TERMINAL_DEST: &str = ".codeflow/ui/cf-ui/look/terminal.json";
const FIXTURE_STATES_DEST: &str = ".codeflow/ui/cf-ui/look/states.json";
const FIXTURE_WEB_CSS_DEST: &str = ".codeflow/ui/cf-ui/look/parts.css";
const FIXTURE_FONT_DEST: &str = ".codeflow/ui/cf-ui/look/fonts/geist-latin-wght-normal.woff2";
const FIXTURE_FONT_LICENCE_DEST: &str = ".codeflow/ui/cf-ui/look/licences/geist.txt";
const FIXTURE_ICON_DEST: &str = ".codeflow/ui/cf-ui/look/icon/docs.svg";
const FIXTURE_ICON_LICENCE_DEST: &str = ".codeflow/ui/cf-ui/look/licences/lucide-icons.txt";
const FIXTURE_PLAIN_DEST: &str = ".codeflow/rules/plain.md";

const FIXTURE_MANIFEST: &str = r#"
schema_version = 1

[[entry]]
src = "rules/plain.md"
dest = ".codeflow/rules/plain.md"
ownership = "managed"
tiers = ["minimal", "standard", "full"]

[[entry]]
src = "agents/skills/cf-ui/SKILL.md"
dest = ".claude/skills/cf-ui/SKILL.md"
ownership = "managed"
tiers = ["standard", "full"]
ui_parts = ["skill"]

[[entry]]
src = "ui/look/terminal.json"
dest = ".codeflow/ui/cf-ui/look/terminal.json"
ownership = "managed"
tiers = ["minimal", "standard", "full"]
ui_parts = ["terminal"]
merge = false

[[entry]]
src = "ui/look/states.json"
dest = ".codeflow/ui/cf-ui/look/states.json"
ownership = "managed"
tiers = ["minimal", "standard", "full"]
ui_parts = ["terminal", "web"]
merge = false

[[entry]]
src = "ui/look/parts.css"
dest = ".codeflow/ui/cf-ui/look/parts.css"
ownership = "managed"
tiers = ["minimal", "standard", "full"]
ui_parts = ["web"]
merge = false

[[entry]]
src = "ui/look/fonts/geist-latin-wght-normal.woff2"
dest = ".codeflow/ui/cf-ui/look/fonts/geist-latin-wght-normal.woff2"
ownership = "managed"
tiers = ["minimal", "standard", "full"]
ui_parts = ["web"]
binary = true

[[entry]]
src = "ui/look/licences/geist.txt"
dest = ".codeflow/ui/cf-ui/look/licences/geist.txt"
ownership = "managed"
tiers = ["minimal", "standard", "full"]
ui_parts = ["web"]
merge = false

[[entry]]
src = "ui/look/icon/docs.svg"
dest = ".codeflow/ui/cf-ui/look/icon/docs.svg"
ownership = "managed"
tiers = ["minimal", "standard", "full"]
ui_parts = ["web"]
merge = false

[[entry]]
src = "ui/look/licences/lucide-icons.txt"
dest = ".codeflow/ui/cf-ui/look/licences/lucide-icons.txt"
ownership = "managed"
tiers = ["minimal", "standard", "full"]
ui_parts = ["web"]
merge = false
"#;

struct FixtureTree {
    _dir: tempfile::TempDir,
    assets_dir: PathBuf,
    ui_dir: PathBuf,
}

impl FixtureTree {
    fn new(font_bytes: &[u8]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let assets_dir = dir.path().join("assets");
        let base = assets_dir.join("base");
        let ui_dir = dir.path().join("ui");

        write_bytes(
            &base.join("scaffold-manifest.toml"),
            FIXTURE_MANIFEST.as_bytes(),
        );
        write_bytes(&base.join("rules/plain.md"), b"# plain rule v1\n");
        write_bytes(
            &base.join("agents/skills/cf-ui/SKILL.md"),
            b"---\nname: cf-ui\ndescription: shared design skill\n---\n",
        );

        write_bytes(
            &ui_dir.join("look/terminal.json"),
            b"{\n  \"schema\": \"cf-terminal/1\",\n  \"width\": 64\n}\n",
        );
        write_bytes(
            &ui_dir.join("look/states.json"),
            b"{\n  \"schema\": \"cf-states/1\"\n}\n",
        );
        write_bytes(
            &ui_dir.join("look/parts.css"),
            b".cfc-card {\n  padding: var(--cf-space-3);\n}\n",
        );
        write_bytes(
            &ui_dir.join("look/fonts/geist-latin-wght-normal.woff2"),
            font_bytes,
        );
        write_bytes(&ui_dir.join("look/licences/geist.txt"), b"SIL OFL 1.1\n");
        write_bytes(
            &ui_dir.join("look/icon/docs.svg"),
            b"<svg viewBox=\"0 0 24 24\"></svg>\n",
        );
        write_bytes(
            &ui_dir.join("look/licences/lucide-icons.txt"),
            b"ISC License\n",
        );

        Self {
            _dir: dir,
            assets_dir,
            ui_dir,
        }
    }

    fn source(&self) -> DirSource {
        DirSource::new(&self.assets_dir)
    }

    fn write_ui(&self, rel: &str, bytes: &[u8]) {
        write_bytes(&self.ui_dir.join(rel), bytes);
    }
}

fn write_bytes(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, bytes).unwrap();
}

fn seed_project(root: &Path, version: &str, ui_toml: Option<&str>) {
    ProjectState {
        schema_version: 1,
        tier: Tier::Standard,
        scaffold_version: version.to_string(),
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
    .unwrap();
    if let Some(extra) = ui_toml {
        let path = ProjectState::path(root);
        let mut text = std::fs::read_to_string(&path).unwrap();
        text.push('\n');
        text.push_str(extra);
        std::fs::write(&path, text).unwrap();
    }
}

fn set_ui_toml(root: &Path, ui_toml: Option<&str>) {
    let path = ProjectState::path(root);
    let text = std::fs::read_to_string(&path).unwrap();
    let mut table: toml::Table = toml::from_str(&text).unwrap();
    table.remove("ui");
    let mut rewritten = toml::to_string_pretty(&table).unwrap();
    if let Some(extra) = ui_toml {
        rewritten.push('\n');
        rewritten.push_str(extra);
    }
    std::fs::write(&path, rewritten).unwrap();
}

fn run_update(
    source: &DirSource,
    root: &Path,
    version: &str,
    force: bool,
) -> codeflow_core::scaffold::Report {
    update(
        source,
        root,
        &UpdateOptions {
            force,
            binary_version: version.to_string(),
            diff_out: None,
        },
    )
    .expect("update succeeds")
}

fn assert_presence(root: &Path, expected_present: &[&str], expected_absent: &[&str]) {
    let installed = InstalledManifest::load_or_default(root, "4.4.0").unwrap();
    for rel in expected_present {
        assert!(root.join(rel).is_file(), "expected file to exist: {rel}");
        assert!(
            installed.files.contains_key(*rel),
            "expected manifest record for: {rel}"
        );
        let disk = std::fs::read(root.join(rel)).unwrap();
        assert_eq!(
            installed.files[*rel].sha256,
            sha256_hex(&disk),
            "recorded checksum mismatch for {rel}"
        );
    }
    for rel in expected_absent {
        assert!(
            !root.join(rel).exists(),
            "expected file to be absent: {rel}"
        );
        assert!(
            !installed.files.contains_key(*rel),
            "expected no manifest record for: {rel}"
        );
    }
}

// --- 1. Choice of parts & no entry ------------------------------------------

#[test]
fn no_ui_entry_installs_nothing_of_cf_ui_and_changes_nothing_else() {
    let tree = FixtureTree::new(&real_font_bytes());
    let project = tempfile::tempdir().unwrap();
    seed_project(project.path(), "4.3.0", None);
    write_bytes(&project.path().join("README.md"), b"user content\n");

    let report = run_update(&tree.source(), project.path(), "4.4.0", false);
    assert!(
        report.warnings.is_empty()
            && report
                .files
                .iter()
                .all(|f| f.action != Action::MissingAsset),
        "deselected ui entries must be skipped cleanly, never missing-asset:\n{report}"
    );

    assert_presence(
        project.path(),
        &[FIXTURE_PLAIN_DEST],
        &[
            FIXTURE_SKILL_DEST,
            FIXTURE_TERMINAL_DEST,
            FIXTURE_STATES_DEST,
            FIXTURE_WEB_CSS_DEST,
            FIXTURE_FONT_DEST,
            FIXTURE_FONT_LICENCE_DEST,
            FIXTURE_ICON_DEST,
            FIXTURE_ICON_LICENCE_DEST,
        ],
    );
    assert!(!project.path().join(".codeflow/ui").exists());
    assert_eq!(
        std::fs::read_to_string(project.path().join("README.md")).unwrap(),
        "user content\n"
    );
}

#[test]
fn parts_skill_only_writes_skill_and_no_ui_module() {
    let tree = FixtureTree::new(&real_font_bytes());
    let project = tempfile::tempdir().unwrap();
    seed_project(project.path(), "4.3.0", Some("[ui]\nparts = [\"skill\"]\n"));

    let report = run_update(&tree.source(), project.path(), "4.4.0", false);
    assert!(
        report.warnings.is_empty()
            && report
                .files
                .iter()
                .all(|f| f.action != Action::MissingAsset),
        "deselected ui entries must be skipped cleanly, never missing-asset:\n{report}"
    );

    assert_presence(
        project.path(),
        &[FIXTURE_PLAIN_DEST, FIXTURE_SKILL_DEST],
        &[
            FIXTURE_TERMINAL_DEST,
            FIXTURE_STATES_DEST,
            FIXTURE_WEB_CSS_DEST,
            FIXTURE_FONT_DEST,
            FIXTURE_FONT_LICENCE_DEST,
            FIXTURE_ICON_DEST,
            FIXTURE_ICON_LICENCE_DEST,
        ],
    );
    assert!(!project.path().join(".codeflow/ui").exists());
}

#[test]
fn parts_terminal_only_writes_terminal_files() {
    let tree = FixtureTree::new(&real_font_bytes());
    let project = tempfile::tempdir().unwrap();
    seed_project(
        project.path(),
        "4.3.0",
        Some("[ui]\nparts = [\"terminal\"]\n"),
    );

    run_update(&tree.source(), project.path(), "4.4.0", false);

    assert_presence(
        project.path(),
        &[
            FIXTURE_PLAIN_DEST,
            FIXTURE_TERMINAL_DEST,
            FIXTURE_STATES_DEST,
        ],
        &[
            FIXTURE_SKILL_DEST,
            FIXTURE_WEB_CSS_DEST,
            FIXTURE_FONT_DEST,
            FIXTURE_FONT_LICENCE_DEST,
            FIXTURE_ICON_DEST,
            FIXTURE_ICON_LICENCE_DEST,
        ],
    );
}

#[test]
fn parts_web_only_writes_web_files_and_licences_without_terminal_json() {
    let tree = FixtureTree::new(&real_font_bytes());
    let project = tempfile::tempdir().unwrap();
    seed_project(project.path(), "4.3.0", Some("[ui]\nparts = [\"web\"]\n"));

    run_update(&tree.source(), project.path(), "4.4.0", false);

    assert_presence(
        project.path(),
        &[
            FIXTURE_PLAIN_DEST,
            FIXTURE_STATES_DEST,
            FIXTURE_WEB_CSS_DEST,
            FIXTURE_FONT_DEST,
            FIXTURE_FONT_LICENCE_DEST,
            FIXTURE_ICON_DEST,
            FIXTURE_ICON_LICENCE_DEST,
        ],
        &[FIXTURE_SKILL_DEST, FIXTURE_TERMINAL_DEST],
    );
}

#[test]
fn parts_skill_and_terminal_writes_both() {
    let tree = FixtureTree::new(&real_font_bytes());
    let project = tempfile::tempdir().unwrap();
    seed_project(
        project.path(),
        "4.3.0",
        Some("[ui]\nparts = [\"skill\", \"terminal\"]\n"),
    );

    run_update(&tree.source(), project.path(), "4.4.0", false);

    assert_presence(
        project.path(),
        &[
            FIXTURE_PLAIN_DEST,
            FIXTURE_SKILL_DEST,
            FIXTURE_TERMINAL_DEST,
            FIXTURE_STATES_DEST,
        ],
        &[
            FIXTURE_WEB_CSS_DEST,
            FIXTURE_FONT_DEST,
            FIXTURE_FONT_LICENCE_DEST,
            FIXTURE_ICON_DEST,
            FIXTURE_ICON_LICENCE_DEST,
        ],
    );
}

#[test]
fn parts_skill_and_web_writes_both() {
    let tree = FixtureTree::new(&real_font_bytes());
    let project = tempfile::tempdir().unwrap();
    seed_project(
        project.path(),
        "4.3.0",
        Some("[ui]\nparts = [\"skill\", \"web\"]\n"),
    );

    run_update(&tree.source(), project.path(), "4.4.0", false);

    assert_presence(
        project.path(),
        &[
            FIXTURE_PLAIN_DEST,
            FIXTURE_SKILL_DEST,
            FIXTURE_STATES_DEST,
            FIXTURE_WEB_CSS_DEST,
            FIXTURE_FONT_DEST,
            FIXTURE_FONT_LICENCE_DEST,
            FIXTURE_ICON_DEST,
            FIXTURE_ICON_LICENCE_DEST,
        ],
        &[FIXTURE_TERMINAL_DEST],
    );
}

#[test]
fn parts_terminal_and_web_writes_full_ui_module() {
    let tree = FixtureTree::new(&real_font_bytes());
    let project = tempfile::tempdir().unwrap();
    seed_project(
        project.path(),
        "4.3.0",
        Some("[ui]\nparts = [\"terminal\", \"web\"]\n"),
    );

    run_update(&tree.source(), project.path(), "4.4.0", false);

    assert_presence(
        project.path(),
        &[
            FIXTURE_PLAIN_DEST,
            FIXTURE_TERMINAL_DEST,
            FIXTURE_STATES_DEST,
            FIXTURE_WEB_CSS_DEST,
            FIXTURE_FONT_DEST,
            FIXTURE_FONT_LICENCE_DEST,
            FIXTURE_ICON_DEST,
            FIXTURE_ICON_LICENCE_DEST,
        ],
        &[FIXTURE_SKILL_DEST],
    );
}

#[test]
fn parts_all_three_writes_skill_terminal_and_web() {
    let tree = FixtureTree::new(&real_font_bytes());
    let project = tempfile::tempdir().unwrap();
    seed_project(
        project.path(),
        "4.3.0",
        Some("[ui]\nparts = [\"skill\", \"terminal\", \"web\"]\n"),
    );

    run_update(&tree.source(), project.path(), "4.4.0", false);

    assert_presence(
        project.path(),
        &[
            FIXTURE_PLAIN_DEST,
            FIXTURE_SKILL_DEST,
            FIXTURE_TERMINAL_DEST,
            FIXTURE_STATES_DEST,
            FIXTURE_WEB_CSS_DEST,
            FIXTURE_FONT_DEST,
            FIXTURE_FONT_LICENCE_DEST,
            FIXTURE_ICON_DEST,
            FIXTURE_ICON_LICENCE_DEST,
        ],
        &[],
    );
}

#[test]
fn parts_empty_writes_no_ui_parts() {
    let tree = FixtureTree::new(&real_font_bytes());
    let project = tempfile::tempdir().unwrap();
    seed_project(project.path(), "4.3.0", Some("[ui]\nparts = []\n"));

    run_update(&tree.source(), project.path(), "4.4.0", false);

    assert_presence(
        project.path(),
        &[FIXTURE_PLAIN_DEST],
        &[
            FIXTURE_SKILL_DEST,
            FIXTURE_TERMINAL_DEST,
            FIXTURE_STATES_DEST,
            FIXTURE_WEB_CSS_DEST,
            FIXTURE_FONT_DEST,
            FIXTURE_FONT_LICENCE_DEST,
            FIXTURE_ICON_DEST,
            FIXTURE_ICON_LICENCE_DEST,
        ],
    );
}

// --- 2. Unknown part refused, nothing written -------------------------------

#[test]
fn unknown_ui_part_is_refused_with_allowed_names_and_writes_nothing() {
    let tree = FixtureTree::new(&real_font_bytes());
    let project = tempfile::tempdir().unwrap();
    seed_project(
        project.path(),
        "4.3.0",
        Some("[ui]\nparts = [\"skill\", \"desktop\"]\n"),
    );
    let before_toml = std::fs::read(ProjectState::path(project.path())).unwrap();

    let err = update(
        &tree.source(),
        project.path(),
        &UpdateOptions {
            force: false,
            binary_version: "4.4.0".to_string(),
            diff_out: None,
        },
    )
    .expect_err("unknown part must refuse");
    let msg = err.to_string();
    assert!(
        msg.contains("skill") && msg.contains("terminal") && msg.contains("web"),
        "error must name allowed parts: {msg}"
    );
    assert!(
        !msg.contains("desktop"),
        "display boundary must not echo project value: {msg}"
    );

    // Nothing was written.
    assert_eq!(
        std::fs::read(ProjectState::path(project.path())).unwrap(),
        before_toml
    );
    assert!(!project.path().join(FIXTURE_PLAIN_DEST).exists());
    assert!(!project.path().join(FIXTURE_SKILL_DEST).exists());
    assert!(!project.path().join(".codeflow/ui").exists());
    assert!(!InstalledManifest::path(project.path()).exists());

    // `update --plan` refuses with the same contract.
    let plan_err = plan::plan(&tree.source(), project.path(), "4.4.0")
        .expect_err("plan must refuse unknown part");
    let plan_msg = plan_err.to_string();
    assert!(
        plan_msg.contains("skill") && plan_msg.contains("terminal") && plan_msg.contains("web"),
        "{plan_msg}"
    );
}

// --- 3. Part taken out: unchanged removed, changed kept and named -----------

#[test]
fn removing_part_deletes_unchanged_and_keeps_and_names_changed() {
    let tree = FixtureTree::new(&real_font_bytes());
    let project = tempfile::tempdir().unwrap();
    seed_project(
        project.path(),
        "4.3.0",
        Some("[ui]\nparts = [\"skill\", \"terminal\", \"web\"]\n"),
    );
    run_update(&tree.source(), project.path(), "4.4.0", false);

    // Modify one text web file and one binary font file locally.
    let edited_css = b".cfc-card {\n  padding: 99px;\n}\n";
    let edited_font: Vec<u8> = vec![0x77, 0x4f, 0x46, 0x32, 0x00, 0xff, 0xfe, 0x01, 0x02];
    write_bytes(&project.path().join(FIXTURE_WEB_CSS_DEST), edited_css);
    write_bytes(&project.path().join(FIXTURE_FONT_DEST), &edited_font);

    // Remove "web", keeping "skill" and "terminal".
    set_ui_toml(
        project.path(),
        Some("[ui]\nparts = [\"skill\", \"terminal\"]\n"),
    );
    let report = run_update(&tree.source(), project.path(), "4.4.0", false);

    // Unchanged web-only files are gone (including licences & icons).
    for removed in [
        FIXTURE_FONT_LICENCE_DEST,
        FIXTURE_ICON_DEST,
        FIXTURE_ICON_LICENCE_DEST,
    ] {
        assert!(
            !project.path().join(removed).exists(),
            "{removed} should be removed"
        );
        assert!(
            report
                .files
                .iter()
                .any(|f| f.dest.as_str() == removed && f.action == Action::Removed),
            "report should mark {removed} Removed: {report}"
        );
    }

    // Modified web files stayed byte for byte and are named in the report.
    assert_eq!(
        std::fs::read(project.path().join(FIXTURE_WEB_CSS_DEST)).unwrap(),
        edited_css
    );
    assert_eq!(
        std::fs::read(project.path().join(FIXTURE_FONT_DEST)).unwrap(),
        edited_font
    );
    for kept in [FIXTURE_WEB_CSS_DEST, FIXTURE_FONT_DEST] {
        assert!(
            report
                .files
                .iter()
                .any(|f| f.dest.as_str() == kept && f.action == Action::KeptUserModified),
            "report should name kept modified file {kept}: {report}"
        );
    }

    // Skill, terminal.json, and shared states.json remain installed and managed.
    assert_presence(
        project.path(),
        &[
            FIXTURE_PLAIN_DEST,
            FIXTURE_SKILL_DEST,
            FIXTURE_TERMINAL_DEST,
            FIXTURE_STATES_DEST,
        ],
        &[],
    );
    let installed = InstalledManifest::load_or_default(project.path(), "4.4.0").unwrap();
    assert!(!installed.files.contains_key(FIXTURE_WEB_CSS_DEST));
    assert!(!installed.files.contains_key(FIXTURE_FONT_DEST));
}

// --- 4. Own change to text UI file (merge = false): no baseline, no line merge

#[test]
fn own_change_to_ui_file_is_kept_across_update() {
    let tree = FixtureTree::new(&real_font_bytes());
    let project = tempfile::tempdir().unwrap();
    seed_project(
        project.path(),
        "4.3.0",
        Some("[ui]\nparts = [\"terminal\", \"web\"]\n"),
    );
    run_update(&tree.source(), project.path(), "4.4.0", false);

    // No baseline copy is kept for merge = false cf-ui files.
    assert!(
        !project
            .path()
            .join(".codeflow/.baseline")
            .join(FIXTURE_WEB_CSS_DEST)
            .exists(),
        "merge = false text file must not store a baseline copy"
    );

    // Local edit to parts.css.
    let local_css = ".cfc-card {\n  padding: var(--cf-space-3);\n}\n\n/* project override */\n.app-custom { color: red; }\n";
    write_bytes(
        &project.path().join(FIXTURE_WEB_CSS_DEST),
        local_css.as_bytes(),
    );

    // (a) Update with no upstream change: local edit stands untouched.
    let report = run_update(&tree.source(), project.path(), "4.4.0", false);
    assert_eq!(
        std::fs::read_to_string(project.path().join(FIXTURE_WEB_CSS_DEST)).unwrap(),
        local_css
    );
    assert!(report
        .files
        .iter()
        .any(|f| f.dest.as_str() == FIXTURE_WEB_CSS_DEST && f.action == Action::KeptUserModified));
    assert!(!project
        .path()
        .join(format!("{FIXTURE_WEB_CSS_DEST}.new"))
        .exists());

    // (b) Upstream change (even non-overlapping): merge = false never line-merges;
    // local file stays verbatim and exact new shipped version lands in `.new`.
    let shipped_v2 = "/* v2 header */\n.cfc-card {\n  padding: var(--cf-space-3);\n}\n";
    tree.write_ui("look/parts.css", shipped_v2.as_bytes());
    let conflict_report = run_update(&tree.source(), project.path(), "4.4.1", false);
    assert!(conflict_report
        .files
        .iter()
        .any(|f| f.dest.as_str() == FIXTURE_WEB_CSS_DEST && f.action == Action::Conflicted));
    assert_eq!(
        std::fs::read_to_string(project.path().join(FIXTURE_WEB_CSS_DEST)).unwrap(),
        local_css,
        "local merge=false text file must stay untouched"
    );
    let proposal_path = project.path().join(format!("{FIXTURE_WEB_CSS_DEST}.new"));
    assert_eq!(
        std::fs::read_to_string(&proposal_path).unwrap(),
        shipped_v2,
        ".new must hold exact shipped text without conflict markers"
    );
    assert!(
        !project
            .path()
            .join(".codeflow/.baseline")
            .join(FIXTURE_WEB_CSS_DEST)
            .exists(),
        "still no baseline copy after conflict"
    );

    // Resolving `.new` (keeping local) and rerunning records v2 checksum and keeps local file.
    std::fs::remove_file(&proposal_path).unwrap();
    let after_resolve = run_update(&tree.source(), project.path(), "4.4.1", false);
    assert!(after_resolve
        .files
        .iter()
        .any(|f| f.dest.as_str() == FIXTURE_WEB_CSS_DEST && f.action == Action::KeptUserModified));
    assert_eq!(
        std::fs::read_to_string(project.path().join(FIXTURE_WEB_CSS_DEST)).unwrap(),
        local_css
    );
    let installed = InstalledManifest::load_or_default(project.path(), "4.4.1").unwrap();
    assert_eq!(
        installed.files[FIXTURE_WEB_CSS_DEST].sha256,
        sha256_hex(shipped_v2.as_bytes())
    );
}

// --- 5. Binary font byte-for-byte survival, no baseline, never 3-way merged -

#[test]
fn font_survives_install_update_local_change_and_conflict_byte_for_byte() {
    let font_v1 = real_font_bytes();
    let mut font_v2 = font_v1.clone();
    font_v2.extend_from_slice(&[0x00, 0xde, 0xad, 0xbe, 0xef, 0xff]);
    let mut font_local = font_v1.clone();
    font_local.extend_from_slice(&[0x00, 0xca, 0xfe, 0xba, 0xbe, 0x80]);
    let mut font_v3 = font_v1.clone();
    font_v3.extend_from_slice(&[0x00, 0x11, 0x22, 0x33, 0xfe, 0xff]);

    let tree = FixtureTree::new(&font_v1);
    let project = tempfile::tempdir().unwrap();
    seed_project(project.path(), "4.3.0", Some("[ui]\nparts = [\"web\"]\n"));
    let font_baseline = project
        .path()
        .join(".codeflow/.baseline")
        .join(FIXTURE_FONT_DEST);

    // (a) First install: exact byte parity, manifest sha256, NO baseline copy.
    run_update(&tree.source(), project.path(), "4.4.0", false);
    assert_eq!(
        std::fs::read(project.path().join(FIXTURE_FONT_DEST)).unwrap(),
        font_v1
    );
    assert!(
        !font_baseline.exists(),
        "binary font must not keep a second copy under .codeflow/.baseline/"
    );
    let installed = InstalledManifest::load_or_default(project.path(), "4.4.0").unwrap();
    assert_eq!(
        installed.files[FIXTURE_FONT_DEST].sha256,
        sha256_hex(&font_v1)
    );

    // (b) Upstream update of unmodified font: replaced byte for byte, still no baseline copy.
    tree.write_ui("look/fonts/geist-latin-wght-normal.woff2", &font_v2);
    let diff_path = project.path().join("update.diff");
    let update_report = update(
        &tree.source(),
        project.path(),
        &UpdateOptions {
            force: false,
            binary_version: "4.4.1".to_string(),
            diff_out: Some(diff_path.clone()),
        },
    )
    .expect("binary update succeeds");
    assert!(update_report
        .files
        .iter()
        .any(|f| f.dest.as_str() == FIXTURE_FONT_DEST && f.action == Action::Changed));
    assert_eq!(
        std::fs::read(project.path().join(FIXTURE_FONT_DEST)).unwrap(),
        font_v2
    );
    assert!(!font_baseline.exists());
    assert!(diff_path.is_file());

    // (c) Changed local binary file with no upstream change: kept byte for byte.
    write_bytes(&project.path().join(FIXTURE_FONT_DEST), &font_local);
    let kept_report = run_update(&tree.source(), project.path(), "4.4.1", false);
    assert!(kept_report
        .files
        .iter()
        .any(|f| f.dest.as_str() == FIXTURE_FONT_DEST && f.action == Action::KeptUserModified));
    assert_eq!(
        std::fs::read(project.path().join(FIXTURE_FONT_DEST)).unwrap(),
        font_local
    );

    // (d) Conflict (local binary edit + new upstream binary v3):
    // 3-way merge must NEVER touch the binary file; local file stays byte for byte,
    // and `.new` holds the exact new shipped binary bytes.
    tree.write_ui("look/fonts/geist-latin-wght-normal.woff2", &font_v3);
    let conflict_plan =
        plan::plan(&tree.source(), project.path(), "4.4.2").expect("plan handles binary conflict");
    assert!(
        conflict_plan
            .paths
            .iter()
            .any(|p| p.path == format!("{FIXTURE_FONT_DEST}.new")),
        "plan should list .new proposal for binary conflict"
    );

    let conflict_report = run_update(&tree.source(), project.path(), "4.4.2", false);
    assert!(conflict_report
        .files
        .iter()
        .any(|f| f.dest.as_str() == FIXTURE_FONT_DEST && f.action == Action::Conflicted));
    assert_eq!(
        std::fs::read(project.path().join(FIXTURE_FONT_DEST)).unwrap(),
        font_local,
        "local binary file must remain untouched byte for byte"
    );
    let proposal_path = project.path().join(format!("{FIXTURE_FONT_DEST}.new"));
    assert_eq!(
        std::fs::read(&proposal_path).unwrap(),
        font_v3,
        ".new must hold exact shipped binary bytes without conflict markers"
    );
    assert!(!font_baseline.exists());

    // Re-running update while `.new` is still present refuses cleanly.
    assert!(
        update(
            &tree.source(),
            project.path(),
            &UpdateOptions {
                force: false,
                binary_version: "4.4.2".to_string(),
                diff_out: None,
            },
        )
        .is_err(),
        "unresolved binary .new must stop the next update"
    );

    // Resolve by keeping local font (removing `.new`) and re-running update.
    std::fs::remove_file(&proposal_path).unwrap();
    let after_resolve = run_update(&tree.source(), project.path(), "4.4.2", false);
    assert!(after_resolve
        .files
        .iter()
        .any(|f| f.dest.as_str() == FIXTURE_FONT_DEST && f.action == Action::KeptUserModified));
    assert_eq!(
        std::fs::read(project.path().join(FIXTURE_FONT_DEST)).unwrap(),
        font_local
    );
    assert!(!font_baseline.exists());
    let installed_after = InstalledManifest::load_or_default(project.path(), "4.4.2").unwrap();
    assert_eq!(
        installed_after.files[FIXTURE_FONT_DEST].sha256,
        sha256_hex(&font_v3)
    );

    // `--force` replaces local binary with shipped v3 byte for byte.
    run_update(&tree.source(), project.path(), "4.4.2", true);
    assert_eq!(
        std::fs::read(project.path().join(FIXTURE_FONT_DEST)).unwrap(),
        font_v3
    );
    assert!(!font_baseline.exists());
}

// --- 6. Interrupted update can be repeated ----------------------------------

#[test]
fn interrupted_ui_update_can_be_repeated_to_completion() {
    let font = real_font_bytes();
    let tree = FixtureTree::new(&font);
    let project = tempfile::tempdir().unwrap();
    seed_project(
        project.path(),
        "4.3.0",
        Some("[ui]\nparts = [\"terminal\", \"web\"]\n"),
    );

    // Simulate a run interrupted halfway: two UI files (one text, one binary font)
    // and one baseline landed on disk before `.codeflow/manifest.json` was written.
    write_bytes(
        &project.path().join(FIXTURE_TERMINAL_DEST),
        &std::fs::read(tree.ui_dir.join("look/terminal.json")).unwrap(),
    );
    write_bytes(&project.path().join(FIXTURE_FONT_DEST), &font);
    write_bytes(
        &project
            .path()
            .join(".codeflow/.baseline")
            .join(FIXTURE_FONT_DEST),
        &font,
    );

    // Repeating update completes cleanly with no conflict and exact bytes.
    let report = run_update(&tree.source(), project.path(), "4.4.0", false);
    assert!(!report.has_conflicts(), "{report}");
    assert_presence(
        project.path(),
        &[
            FIXTURE_PLAIN_DEST,
            FIXTURE_TERMINAL_DEST,
            FIXTURE_STATES_DEST,
            FIXTURE_WEB_CSS_DEST,
            FIXTURE_FONT_DEST,
            FIXTURE_FONT_LICENCE_DEST,
            FIXTURE_ICON_DEST,
            FIXTURE_ICON_LICENCE_DEST,
        ],
        &[],
    );
    assert_eq!(
        std::fs::read(project.path().join(FIXTURE_FONT_DEST)).unwrap(),
        font
    );

    // A second repeat is an idempotent no-op.
    let repeat = run_update(&tree.source(), project.path(), "4.4.0", false);
    assert!(!repeat.has_conflicts(), "{repeat}");
    for rel in [
        FIXTURE_TERMINAL_DEST,
        FIXTURE_FONT_DEST,
        FIXTURE_WEB_CSS_DEST,
    ] {
        assert!(repeat
            .files
            .iter()
            .any(|f| f.dest.as_str() == rel && f.action == Action::Unchanged));
    }
}
