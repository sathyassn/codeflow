//! Finish tests for `codeflow update` shipping the shared design module `cf-ui`
//! (TSK-1842): part selection via `[ui] parts`, empty default when absent,
//! unknown part refusal, removing parts, shared `.codeflow/ui/look/` staying
//! while any needing part remains, keeping local edits without baseline copy or
//! 3-way line merge (`merge = false`), binary font byte-for-byte survival,
//! interrupted update recovery, checksum parity with `ui/MANIFEST.json`, and
//! upgrading a repository initialized at 4.3.0.

use std::collections::BTreeMap;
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
const FIXTURE_TERMINAL_DEST: &str = ".codeflow/ui/look/terminal.json";
const FIXTURE_STATES_DEST: &str = ".codeflow/ui/look/states.json";
const FIXTURE_LOOK_CSS_DEST: &str = ".codeflow/ui/look/parts.css";
const FIXTURE_FONT_DEST: &str = ".codeflow/ui/look/fonts/geist-latin-wght-normal.woff2";
const FIXTURE_FONT_LICENCE_DEST: &str = ".codeflow/ui/look/licences/geist.txt";
const FIXTURE_ICON_DEST: &str = ".codeflow/ui/look/icon/docs.svg";
const FIXTURE_ICON_LICENCE_DEST: &str = ".codeflow/ui/look/licences/lucide-icons.txt";
const FIXTURE_WEB_ONLY_DEST: &str = ".codeflow/ui/parts/parts.css";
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
source = "ui"
src = "look/terminal.json"
dest = ".codeflow/ui/look/terminal.json"
ownership = "managed"
tiers = ["minimal", "standard", "full"]
ui_parts = ["skill", "terminal", "web"]
merge = false

[[entry]]
source = "ui"
src = "look/states.json"
dest = ".codeflow/ui/look/states.json"
ownership = "managed"
tiers = ["minimal", "standard", "full"]
ui_parts = ["skill", "terminal", "web"]
merge = false

[[entry]]
source = "ui"
src = "look/parts.css"
dest = ".codeflow/ui/look/parts.css"
ownership = "managed"
tiers = ["minimal", "standard", "full"]
ui_parts = ["skill", "web"]
merge = false

[[entry]]
source = "ui"
src = "look/fonts/geist-latin-wght-normal.woff2"
dest = ".codeflow/ui/look/fonts/geist-latin-wght-normal.woff2"
ownership = "managed"
tiers = ["minimal", "standard", "full"]
ui_parts = ["skill", "web"]
merge = false
binary = true

[[entry]]
source = "ui"
src = "look/licences/geist.txt"
dest = ".codeflow/ui/look/licences/geist.txt"
ownership = "managed"
tiers = ["minimal", "standard", "full"]
ui_parts = ["skill", "web"]
merge = false

[[entry]]
source = "ui"
src = "look/icon/docs.svg"
dest = ".codeflow/ui/look/icon/docs.svg"
ownership = "managed"
tiers = ["minimal", "standard", "full"]
ui_parts = ["skill", "web"]
merge = false

[[entry]]
source = "ui"
src = "look/licences/lucide-icons.txt"
dest = ".codeflow/ui/look/licences/lucide-icons.txt"
ownership = "managed"
tiers = ["minimal", "standard", "full"]
ui_parts = ["skill", "web"]
merge = false

[[entry]]
source = "ui"
src = "parts/parts.css"
dest = ".codeflow/ui/parts/parts.css"
ownership = "managed"
tiers = ["minimal", "standard", "full"]
ui_parts = ["web"]
merge = false
"#;

struct FixtureTree {
    _temp: tempfile::TempDir,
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
        write_bytes(
            &ui_dir.join("parts/parts.css"),
            b".cfc-board { display: grid; }\n",
        );

        Self {
            _temp: dir,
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
            FIXTURE_LOOK_CSS_DEST,
            FIXTURE_FONT_DEST,
            FIXTURE_FONT_LICENCE_DEST,
            FIXTURE_ICON_DEST,
            FIXTURE_ICON_LICENCE_DEST,
            FIXTURE_WEB_ONLY_DEST,
        ],
    );
    assert!(!project.path().join(".codeflow/ui").exists());
    assert_eq!(
        std::fs::read_to_string(project.path().join("README.md")).unwrap(),
        "user content\n"
    );
}

#[test]
fn parts_skill_only_writes_skill_and_shared_look() {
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
        &[
            FIXTURE_PLAIN_DEST,
            FIXTURE_SKILL_DEST,
            FIXTURE_TERMINAL_DEST,
            FIXTURE_STATES_DEST,
            FIXTURE_LOOK_CSS_DEST,
            FIXTURE_FONT_DEST,
            FIXTURE_FONT_LICENCE_DEST,
            FIXTURE_ICON_DEST,
            FIXTURE_ICON_LICENCE_DEST,
        ],
        &[FIXTURE_WEB_ONLY_DEST],
    );
}

#[test]
fn parts_terminal_only_writes_terminal_files_under_look() {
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
            FIXTURE_LOOK_CSS_DEST,
            FIXTURE_FONT_DEST,
            FIXTURE_FONT_LICENCE_DEST,
            FIXTURE_ICON_DEST,
            FIXTURE_ICON_LICENCE_DEST,
            FIXTURE_WEB_ONLY_DEST,
        ],
    );
}

#[test]
fn parts_web_only_writes_look_and_web_parts_without_skill() {
    let tree = FixtureTree::new(&real_font_bytes());
    let project = tempfile::tempdir().unwrap();
    seed_project(project.path(), "4.3.0", Some("[ui]\nparts = [\"web\"]\n"));

    run_update(&tree.source(), project.path(), "4.4.0", false);

    assert_presence(
        project.path(),
        &[
            FIXTURE_PLAIN_DEST,
            FIXTURE_TERMINAL_DEST,
            FIXTURE_STATES_DEST,
            FIXTURE_LOOK_CSS_DEST,
            FIXTURE_FONT_DEST,
            FIXTURE_FONT_LICENCE_DEST,
            FIXTURE_ICON_DEST,
            FIXTURE_ICON_LICENCE_DEST,
            FIXTURE_WEB_ONLY_DEST,
        ],
        &[FIXTURE_SKILL_DEST],
    );
}

#[test]
fn parts_skill_and_terminal_writes_skill_and_look_without_web_only() {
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
            FIXTURE_LOOK_CSS_DEST,
            FIXTURE_FONT_DEST,
            FIXTURE_FONT_LICENCE_DEST,
            FIXTURE_ICON_DEST,
            FIXTURE_ICON_LICENCE_DEST,
        ],
        &[FIXTURE_WEB_ONLY_DEST],
    );
}

#[test]
fn parts_skill_and_web_writes_skill_look_and_web() {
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
            FIXTURE_TERMINAL_DEST,
            FIXTURE_STATES_DEST,
            FIXTURE_LOOK_CSS_DEST,
            FIXTURE_FONT_DEST,
            FIXTURE_FONT_LICENCE_DEST,
            FIXTURE_ICON_DEST,
            FIXTURE_ICON_LICENCE_DEST,
            FIXTURE_WEB_ONLY_DEST,
        ],
        &[],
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
            FIXTURE_LOOK_CSS_DEST,
            FIXTURE_FONT_DEST,
            FIXTURE_FONT_LICENCE_DEST,
            FIXTURE_ICON_DEST,
            FIXTURE_ICON_LICENCE_DEST,
            FIXTURE_WEB_ONLY_DEST,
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
            FIXTURE_LOOK_CSS_DEST,
            FIXTURE_FONT_DEST,
            FIXTURE_FONT_LICENCE_DEST,
            FIXTURE_ICON_DEST,
            FIXTURE_ICON_LICENCE_DEST,
            FIXTURE_WEB_ONLY_DEST,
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
            FIXTURE_LOOK_CSS_DEST,
            FIXTURE_FONT_DEST,
            FIXTURE_FONT_LICENCE_DEST,
            FIXTURE_ICON_DEST,
            FIXTURE_ICON_LICENCE_DEST,
            FIXTURE_WEB_ONLY_DEST,
        ],
    );
}

// --- 2. Unknown part refused, nothing written -------------------------------

/// 4.3.1 knew no `[ui]`, so a project may use that name for something else.
/// Such a section stays as it is, nothing of cf-ui is installed, and both
/// `update` and `update --plan` go on and say so.
#[test]
fn a_ui_section_in_another_form_warns_and_the_update_goes_on() {
    let tree = FixtureTree::new(&real_font_bytes());
    for ui in [
        "[ui]\nparts = [\"skill\", \"desktop\"]\n",
        "[ui]\nparts = \"header\"\n",
        "[ui]\nparts = [1]\n",
    ] {
        let project = tempfile::tempdir().unwrap();
        seed_project(project.path(), "4.3.0", Some(ui));

        let planned = plan::plan(&tree.source(), project.path(), "4.4.0").expect("plan goes on");
        let lines = planned.lines();
        assert!(
            lines
                .iter()
                .any(|line| line.contains("warning: ") && line.contains("skill, terminal, web")),
            "{lines:?}"
        );
        assert!(planned.json().contains("\"warnings\":["), "{ui}");

        let report = update(&tree.source(), project.path(), &to_440()).expect("update goes on");
        assert_eq!(report.warnings.len(), 1, "{:?}", report.warnings);
        let warning = &report.warnings[0];
        assert!(warning.contains("skill, terminal, web"), "{warning}");
        assert!(
            !warning.contains("desktop") && !warning.contains("header"),
            "display boundary must not echo project value: {warning}"
        );
        assert!(project.path().join(FIXTURE_PLAIN_DEST).exists());
        assert!(!project.path().join(".codeflow/ui").exists());
        let toml: toml::Table =
            toml::from_str(&std::fs::read_to_string(ProjectState::path(project.path())).unwrap())
                .unwrap();
        let asked: toml::Table = toml::from_str(ui).unwrap();
        assert_eq!(toml.get("ui"), asked.get("ui"), "the section stays");
    }
}

/// Once parts are installed, a part name the binary does not know is a
/// mistake: read as "no part" it would delete them. Both commands refuse,
/// name the allowed parts and write nothing.
#[test]
fn unknown_ui_part_is_refused_where_parts_are_installed() {
    let tree = FixtureTree::new(&real_font_bytes());
    let project = tempfile::tempdir().unwrap();
    seed_project(project.path(), "4.3.0", Some("[ui]\nparts = [\"skill\"]\n"));
    update(&tree.source(), project.path(), &to_440()).expect("the part installs");
    set_ui_toml(
        project.path(),
        Some("[ui]\nparts = [\"skill\", \"desktop\"]\n"),
    );
    let kept = [
        ProjectState::path(project.path()),
        InstalledManifest::path(project.path()),
        project.path().join(FIXTURE_SKILL_DEST),
    ];
    let read = || kept.each_ref().map(|path| std::fs::read(path).unwrap());
    let before = read();

    let refused = update(&tree.source(), project.path(), &to_440())
        .expect_err("unknown part must refuse")
        .to_string();
    let plan_refused = plan::plan(&tree.source(), project.path(), "4.4.0")
        .expect_err("plan must refuse unknown part")
        .to_string();
    for message in [refused, plan_refused] {
        assert!(message.contains("skill, terminal, web"), "{message}");
        assert!(!message.contains("desktop"), "{message}");
    }
    assert_eq!(read(), before);
}

fn to_440() -> UpdateOptions {
    UpdateOptions {
        force: false,
        binary_version: "4.4.0".to_string(),
        diff_out: None,
    }
}

// --- 3. Part taken out & shared look lifecycle ------------------------------

#[test]
fn removing_part_deletes_unchanged_and_keeps_and_names_changed() {
    let tree = FixtureTree::new(&real_font_bytes());
    let project = tempfile::tempdir().unwrap();
    seed_project(
        project.path(),
        "4.3.0",
        Some("[ui]\nparts = [\"terminal\", \"web\"]\n"),
    );
    run_update(&tree.source(), project.path(), "4.4.0", false);

    // Modify one text look file and one binary font file locally.
    let edited_css = b".cfc-card {\n  padding: 99px;\n}\n";
    let edited_font: Vec<u8> = vec![0x77, 0x4f, 0x46, 0x32, 0x00, 0xff, 0xfe, 0x01, 0x02];
    write_bytes(&project.path().join(FIXTURE_LOOK_CSS_DEST), edited_css);
    write_bytes(&project.path().join(FIXTURE_FONT_DEST), &edited_font);

    // Remove "web", keeping only "terminal".
    set_ui_toml(project.path(), Some("[ui]\nparts = [\"terminal\"]\n"));
    let report = run_update(&tree.source(), project.path(), "4.4.0", false);

    // Unchanged web-only and non-terminal look files are gone.
    for removed in [
        FIXTURE_WEB_ONLY_DEST,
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

    // Modified files stayed byte for byte and are named in the report.
    assert_eq!(
        std::fs::read(project.path().join(FIXTURE_LOOK_CSS_DEST)).unwrap(),
        edited_css
    );
    assert_eq!(
        std::fs::read(project.path().join(FIXTURE_FONT_DEST)).unwrap(),
        edited_font
    );
    for kept in [FIXTURE_LOOK_CSS_DEST, FIXTURE_FONT_DEST] {
        assert!(
            report
                .files
                .iter()
                .any(|f| f.dest.as_str() == kept && f.action == Action::KeptUserModified),
            "report should name kept modified file {kept}: {report}"
        );
    }

    // Terminal files remain installed and managed under .codeflow/ui/look/.
    assert_presence(
        project.path(),
        &[
            FIXTURE_PLAIN_DEST,
            FIXTURE_TERMINAL_DEST,
            FIXTURE_STATES_DEST,
        ],
        &[],
    );
    let installed = InstalledManifest::load_or_default(project.path(), "4.4.0").unwrap();
    assert!(!installed.files.contains_key(FIXTURE_LOOK_CSS_DEST));
    assert!(!installed.files.contains_key(FIXTURE_FONT_DEST));
}

#[test]
fn shared_look_stays_while_any_needing_part_remains_and_leaves_when_none_does() {
    let tree = FixtureTree::new(&real_font_bytes());
    let project = tempfile::tempdir().unwrap();
    seed_project(
        project.path(),
        "4.3.0",
        Some("[ui]\nparts = [\"skill\", \"terminal\", \"web\"]\n"),
    );
    run_update(&tree.source(), project.path(), "4.4.0", false);

    // 1. Remove "web", leaving ["skill", "terminal"]: web-only parts/parts.css goes,
    //    but the entire shared .codeflow/ui/look/ stays because "skill" still needs it.
    set_ui_toml(
        project.path(),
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
            FIXTURE_LOOK_CSS_DEST,
            FIXTURE_FONT_DEST,
            FIXTURE_FONT_LICENCE_DEST,
            FIXTURE_ICON_DEST,
            FIXTURE_ICON_LICENCE_DEST,
        ],
        &[FIXTURE_WEB_ONLY_DEST],
    );

    // 2. Remove "skill", leaving ["terminal"]: full look leaves, while
    //    terminal.json and states.json remain in .codeflow/ui/look/.
    set_ui_toml(project.path(), Some("[ui]\nparts = [\"terminal\"]\n"));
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
            FIXTURE_LOOK_CSS_DEST,
            FIXTURE_FONT_DEST,
            FIXTURE_FONT_LICENCE_DEST,
            FIXTURE_ICON_DEST,
            FIXTURE_ICON_LICENCE_DEST,
            FIXTURE_WEB_ONLY_DEST,
        ],
    );

    // 3. Remove [ui] altogether: no chosen part needs .codeflow/ui/look/, so it leaves cleanly.
    set_ui_toml(project.path(), None);
    run_update(&tree.source(), project.path(), "4.4.0", false);
    assert_presence(
        project.path(),
        &[FIXTURE_PLAIN_DEST],
        &[
            FIXTURE_SKILL_DEST,
            FIXTURE_TERMINAL_DEST,
            FIXTURE_STATES_DEST,
            FIXTURE_LOOK_CSS_DEST,
            FIXTURE_FONT_DEST,
            FIXTURE_FONT_LICENCE_DEST,
            FIXTURE_ICON_DEST,
            FIXTURE_ICON_LICENCE_DEST,
            FIXTURE_WEB_ONLY_DEST,
        ],
    );
    assert!(!project.path().join(".codeflow/ui").exists());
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
            .join(FIXTURE_LOOK_CSS_DEST)
            .exists(),
        "merge = false text file must not store a baseline copy"
    );

    // Local edit to look/parts.css.
    let local_css = ".cfc-card {\n  padding: var(--cf-space-3);\n}\n\n/* project override */\n.app-custom { color: red; }\n";
    write_bytes(
        &project.path().join(FIXTURE_LOOK_CSS_DEST),
        local_css.as_bytes(),
    );

    // (a) Update with no upstream change: local edit stands untouched.
    let report = run_update(&tree.source(), project.path(), "4.4.0", false);
    assert_eq!(
        std::fs::read_to_string(project.path().join(FIXTURE_LOOK_CSS_DEST)).unwrap(),
        local_css
    );
    assert!(report.files.iter().any(|f| {
        f.dest.as_str() == FIXTURE_LOOK_CSS_DEST && f.action == Action::KeptUserModified
    }));
    assert!(!project
        .path()
        .join(format!("{FIXTURE_LOOK_CSS_DEST}.new"))
        .exists());

    // (b) Upstream change (even non-overlapping): merge = false never line-merges;
    // local file stays verbatim and exact new shipped version lands in `.new`.
    let shipped_v2 = "/* v2 header */\n.cfc-card {\n  padding: var(--cf-space-3);\n}\n";
    tree.write_ui("look/parts.css", shipped_v2.as_bytes());
    let conflict_report = run_update(&tree.source(), project.path(), "4.4.1", false);
    assert!(conflict_report
        .files
        .iter()
        .any(|f| f.dest.as_str() == FIXTURE_LOOK_CSS_DEST && f.action == Action::Conflicted));
    assert_eq!(
        std::fs::read_to_string(project.path().join(FIXTURE_LOOK_CSS_DEST)).unwrap(),
        local_css,
        "local merge=false text file must stay untouched"
    );
    let proposal_path = project.path().join(format!("{FIXTURE_LOOK_CSS_DEST}.new"));
    assert_eq!(
        std::fs::read_to_string(&proposal_path).unwrap(),
        shipped_v2,
        ".new must hold exact shipped text without conflict markers"
    );
    assert!(
        !project
            .path()
            .join(".codeflow/.baseline")
            .join(FIXTURE_LOOK_CSS_DEST)
            .exists(),
        "still no baseline copy after conflict"
    );

    // Resolving `.new` (keeping local) and rerunning records v2 checksum and keeps local file.
    std::fs::remove_file(&proposal_path).unwrap();
    let after_resolve = run_update(&tree.source(), project.path(), "4.4.1", false);
    assert!(after_resolve.files.iter().any(|f| {
        f.dest.as_str() == FIXTURE_LOOK_CSS_DEST && f.action == Action::KeptUserModified
    }));
    assert_eq!(
        std::fs::read_to_string(project.path().join(FIXTURE_LOOK_CSS_DEST)).unwrap(),
        local_css
    );
    let installed = InstalledManifest::load_or_default(project.path(), "4.4.1").unwrap();
    assert_eq!(
        installed.files[FIXTURE_LOOK_CSS_DEST].sha256,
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

    font_conflict_keeps_the_local_bytes(&tree, &project, &font_local, &font_v3);
}

/// Step (d) of the font test: a local binary edit and a new upstream binary.
/// 3-way merge must NEVER touch the binary file; local file stays byte for
/// byte, `.new` holds the exact new shipped bytes, and resolving keeps local.
fn font_conflict_keeps_the_local_bytes(
    tree: &FixtureTree,
    project: &tempfile::TempDir,
    font_local: &[u8],
    font_v3: &[u8],
) {
    let font_baseline = project
        .path()
        .join(".codeflow/.baseline")
        .join(FIXTURE_FONT_DEST);
    tree.write_ui("look/fonts/geist-latin-wght-normal.woff2", font_v3);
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
        sha256_hex(font_v3)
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
    // landed on disk before `.codeflow/manifest.json` was written.
    write_bytes(
        &project.path().join(FIXTURE_TERMINAL_DEST),
        &std::fs::read(tree.ui_dir.join("look/terminal.json")).unwrap(),
    );
    write_bytes(&project.path().join(FIXTURE_FONT_DEST), &font);

    // Repeating update completes cleanly with no conflict and exact bytes.
    let report = run_update(&tree.source(), project.path(), "4.4.0", false);
    assert!(!report.has_conflicts(), "{report}");
    assert_presence(
        project.path(),
        &[
            FIXTURE_PLAIN_DEST,
            FIXTURE_TERMINAL_DEST,
            FIXTURE_STATES_DEST,
            FIXTURE_LOOK_CSS_DEST,
            FIXTURE_FONT_DEST,
            FIXTURE_FONT_LICENCE_DEST,
            FIXTURE_ICON_DEST,
            FIXTURE_ICON_LICENCE_DEST,
            FIXTURE_WEB_ONLY_DEST,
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
        FIXTURE_LOOK_CSS_DEST,
        FIXTURE_WEB_ONLY_DEST,
    ] {
        assert!(repeat
            .files
            .iter()
            .any(|f| f.dest.as_str() == rel && f.action == Action::Unchanged));
    }
}

// --- 7. Real ui/MANIFEST.json checksum parity and licence invariant ---------

#[test]
fn installed_ui_checksums_match_ui_manifest_json_and_licences_travel_with_fonts_and_icons() {
    let root = repo_root();
    let ui_manifest_text =
        std::fs::read_to_string(root.join("ui/MANIFEST.json")).expect("ui/MANIFEST.json reads");
    let ui_manifest: serde_json::Value =
        serde_json::from_str(&ui_manifest_text).expect("ui/MANIFEST.json parses");
    let expected_files: BTreeMap<String, String> = ui_manifest["files"]
        .as_object()
        .expect("ui/MANIFEST.json has files map")
        .iter()
        .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string()))
        .collect();
    assert!(!expected_files.is_empty());

    let project = tempfile::tempdir().unwrap();
    seed_project(
        project.path(),
        "4.3.0",
        Some("[ui]\nparts = [\"terminal\", \"web\"]\n"),
    );

    let assets = DirSource::new(root.join("assets"));
    run_update(&assets, project.path(), env!("CARGO_PKG_VERSION"), false);

    let installed = InstalledManifest::load_or_default(project.path(), "unused").unwrap();

    for (rel, expected_sha) in &expected_files {
        let dest = format!(".codeflow/ui/{rel}");
        let disk = std::fs::read(project.path().join(&dest))
            .unwrap_or_else(|e| panic!("missing installed ui file {dest}: {e}"));
        assert_eq!(
            sha256_hex(&disk),
            *expected_sha,
            "on-disk sha256 mismatch for {dest}"
        );
        let rec = installed
            .files
            .get(&dest)
            .unwrap_or_else(|| panic!("manifest missing {dest}"));
        assert_eq!(
            rec.sha256, *expected_sha,
            "manifest sha256 mismatch for {dest}"
        );
        assert!(
            !project
                .path()
                .join(".codeflow/.baseline")
                .join(&dest)
                .exists(),
            "cf-ui file {dest} must not keep a second copy under .codeflow/.baseline/"
        );
    }

    // Licences always travel with fonts and icons (verified on skill-only and web-only).
    for parts_toml in ["[ui]\nparts = [\"skill\"]\n", "[ui]\nparts = [\"web\"]\n"] {
        let repo = tempfile::tempdir().unwrap();
        seed_project(repo.path(), "4.3.0", Some(parts_toml));
        run_update(&assets, repo.path(), env!("CARGO_PKG_VERSION"), false);
        for licence in [
            ".codeflow/ui/look/licences/geist.txt",
            ".codeflow/ui/look/licences/geist-mono.txt",
            ".codeflow/ui/look/licences/source-serif-4.txt",
            ".codeflow/ui/look/licences/lucide-icons.txt",
        ] {
            assert!(
                repo.path().join(licence).is_file(),
                "{parts_toml}: install must carry licence {licence}"
            );
        }
    }

    // Terminal-only writes only terminal.json and states.json under .codeflow/ui/look/.
    let term_only = tempfile::tempdir().unwrap();
    seed_project(
        term_only.path(),
        "4.3.0",
        Some("[ui]\nparts = [\"terminal\"]\n"),
    );
    run_update(&assets, term_only.path(), env!("CARGO_PKG_VERSION"), false);
    assert!(term_only
        .path()
        .join(".codeflow/ui/look/terminal.json")
        .is_file());
    assert!(term_only
        .path()
        .join(".codeflow/ui/look/states.json")
        .is_file());
    assert!(!term_only
        .path()
        .join(".codeflow/ui/look/cf-ui.css")
        .exists());
    assert!(!term_only
        .path()
        .join(".codeflow/ui/parts/parts.css")
        .exists());
}

// --- 8. Repository set up by 4.3.0 ------------------------------------------

#[test]
fn update_on_repository_set_up_by_4_3_0() {
    let root = repo_root();
    let assets = DirSource::new(root.join("assets"));
    let project = tempfile::tempdir().unwrap();

    // Set up a repository as 4.3.0 leaves it (no [ui] section).
    seed_project(project.path(), "4.3.0", None);
    run_update(&assets, project.path(), "4.3.0", false);
    assert!(
        !project.path().join(".codeflow/ui").exists(),
        "4.3.0 setup without [ui] must not create .codeflow/ui"
    );
    let manifest_430 = InstalledManifest::load_or_default(project.path(), "4.3.0").unwrap();
    assert!(
        manifest_430
            .files
            .keys()
            .all(|dest| !dest.starts_with(".codeflow/ui/")),
        "4.3.0 setup must record no .codeflow/ui/ files"
    );

    // Upgrade to 4.4.0 without adding [ui]: still no .codeflow/ui/, nothing breaks.
    let no_ui_report = run_update(&assets, project.path(), "4.4.0", false);
    assert!(!no_ui_report.has_conflicts(), "{no_ui_report}");
    assert!(!project.path().join(".codeflow/ui").exists());
    let state_after = ProjectState::load(project.path()).unwrap();
    assert_eq!(state_after.scaffold_version, "4.4.0");

    // Opt in to [ui] parts = ["terminal", "web"] and update again.
    set_ui_toml(
        project.path(),
        Some("[ui]\nparts = [\"terminal\", \"web\"]\n"),
    );
    let opt_in_report = run_update(&assets, project.path(), "4.4.0", false);
    assert!(!opt_in_report.has_conflicts(), "{opt_in_report}");
    assert!(project
        .path()
        .join(".codeflow/ui/look/terminal.json")
        .is_file());
    assert!(project
        .path()
        .join(".codeflow/ui/look/fonts/geist-latin-wght-normal.woff2")
        .is_file());
    assert!(project
        .path()
        .join(".codeflow/ui/look/licences/geist.txt")
        .is_file());
    assert!(project.path().join(".codeflow/ui/board/index.ts").is_file());
    assert!(!project
        .path()
        .join(".codeflow/.baseline/.codeflow/ui")
        .exists());
    // `[ui]` survived `ProjectState::store`.
    let raw_toml = std::fs::read_to_string(ProjectState::path(project.path())).unwrap();
    assert!(raw_toml.contains("[ui]") && raw_toml.contains("terminal") && raw_toml.contains("web"));
}
