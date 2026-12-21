//! A full gate that requires a gate grant refuses before any target starts
//! unless a valid, unexpired grant names the `HEAD` commit; with no
//! requirement the gate runs as before.

use std::path::Path;
use std::process::Output;
use std::time::{SystemTime, UNIX_EPOCH};

use super::{command, repo, stderr};

/// One full target that leaves `ran.txt`, so a run that started a target
/// is seen on disk.
const CONFIG: &str = r#"{"schema_version":"1.0","targets":[{"name":"mark","runner":"custom","modes":{"full":{"command":"echo ran> ran.txt"}}}]}"#;

fn head(dir: &Path) -> String {
    let out = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .current_dir(dir)
        .output()
        .expect("git runs");
    assert!(out.status.success());
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn require_in_project(dir: &Path) {
    std::fs::write(
        dir.join(".codeflow/project.toml"),
        "[testing]\nrequire_gate_grant = true\n",
    )
    .unwrap();
}

/// A strict full run, with the requirement set in the environment when
/// `require` and the grant file named when `grant` is given; neither is
/// inherited from the test's own environment.
fn full(dir: &Path, home: &Path, require: bool, grant: Option<&str>) -> Output {
    let mut cmd = command(dir, home, &["test", "--mode", "full", "--strict"]);
    cmd.env_remove("CODEFLOW_REQUIRE_GATE_GRANT")
        .env_remove("CODEFLOW_GATE_GRANT_FILE");
    if require {
        cmd.env("CODEFLOW_REQUIRE_GATE_GRANT", "1");
    }
    if let Some(grant) = grant {
        cmd.env("CODEFLOW_GATE_GRANT_FILE", grant);
    }
    cmd.output().expect("codeflow runs")
}

fn text(out: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&out.stdout), stderr(out))
}

fn assert_refused(dir: &Path, out: &Output, want: &str) {
    let text = text(out);
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(
        text.contains("codeflow test: refused: full gate requires a gate grant"),
        "{text}"
    );
    assert!(text.contains(want), "{text}");
    assert!(!dir.join("ran.txt").exists(), "a target ran: {text}");
}

fn write_grant(folder: &Path, commit: &str, expires_at: u64) -> String {
    let path = folder.join("grant.json");
    std::fs::write(
        &path,
        format!(r#"{{"version":1,"mode":"full","commit":"{commit}","expires_at":{expires_at}}}"#),
    )
    .unwrap();
    path.to_str().unwrap().to_string()
}

/// (d) No requirement: the full gate runs exactly as before.
#[test]
fn without_a_requirement_the_full_gate_runs() {
    let dir = repo(CONFIG);
    let home = tempfile::tempdir().unwrap();
    let out = full(dir.path(), home.path(), false, None);
    assert!(out.status.success(), "{}", text(&out));
    assert!(dir.path().join("ran.txt").exists(), "{}", text(&out));
    assert!(!text(&out).contains("gate grant"), "{}", text(&out));
}

/// (a) Required by the project and no grant named: refused, nothing ran.
#[test]
fn a_required_grant_that_is_missing_refuses() {
    let dir = repo(CONFIG);
    require_in_project(dir.path());
    let home = tempfile::tempdir().unwrap();
    let out = full(dir.path(), home.path(), false, None);
    assert_refused(dir.path(), &out, "CODEFLOW_GATE_GRANT_FILE is not set");

    // Required by the environment, naming a grant that does not exist.
    let dir = repo(CONFIG);
    let grants = tempfile::tempdir().unwrap();
    let absent = grants.path().join("absent.json");
    let out = full(dir.path(), home.path(), true, absent.to_str());
    assert_refused(dir.path(), &out, "cannot read grant");
}

/// (b) Required with an expired or malformed grant: refused, nothing ran.
#[test]
fn an_expired_or_malformed_grant_refuses() {
    let dir = repo(CONFIG);
    require_in_project(dir.path());
    let home = tempfile::tempdir().unwrap();
    let grants = tempfile::tempdir().unwrap();

    let expired = write_grant(grants.path(), &head(dir.path()), now() - 5);
    let out = full(dir.path(), home.path(), false, Some(&expired));
    assert_refused(dir.path(), &out, "expired");

    let malformed = grants.path().join("bad.json");
    std::fs::write(&malformed, "{not json").unwrap();
    let out = full(dir.path(), home.path(), false, malformed.to_str());
    assert_refused(dir.path(), &out, "malformed");

    let other_commit = write_grant(grants.path(), &"a".repeat(40), now() + 600);
    let out = full(dir.path(), home.path(), false, Some(&other_commit));
    assert_refused(dir.path(), &out, "but HEAD is");
}

/// (c) Required with a valid, unexpired grant for HEAD: the gate runs.
#[test]
fn a_valid_grant_admits_the_full_gate() {
    let dir = repo(CONFIG);
    require_in_project(dir.path());
    let home = tempfile::tempdir().unwrap();
    let grants = tempfile::tempdir().unwrap();
    let grant = write_grant(grants.path(), &head(dir.path()), now() + 600);
    let out = full(dir.path(), home.path(), false, Some(&grant));
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("gate grant accepted"), "{}", text(&out));
    assert!(dir.path().join("ran.txt").exists(), "{}", text(&out));
}

/// Quick runs never need a grant, even where full runs do.
#[test]
fn quick_runs_need_no_grant() {
    let dir = repo(
        r#"{"schema_version":"1.0","targets":[{"name":"mark","runner":"custom","modes":{"quick":{"command":"echo ran> ran.txt"}}}]}"#,
    );
    require_in_project(dir.path());
    let home = tempfile::tempdir().unwrap();
    let mut cmd = command(
        dir.path(),
        home.path(),
        &["test", "--mode", "quick", "--strict"],
    );
    let out = cmd
        .env("CODEFLOW_REQUIRE_GATE_GRANT", "1")
        .env_remove("CODEFLOW_GATE_GRANT_FILE")
        .output()
        .expect("codeflow runs");
    assert!(out.status.success(), "{}", text(&out));
    assert!(dir.path().join("ran.txt").exists(), "{}", text(&out));
}

/// A malformed `[testing] require_gate_grant` refuses even when the
/// environment requires a grant and a valid grant is named: both sources
/// are validated before either decides.
#[test]
fn a_malformed_project_setting_refuses_even_when_the_environment_requires() {
    let dir = repo(CONFIG);
    std::fs::write(
        dir.path().join(".codeflow/project.toml"),
        "[testing]\nrequire_gate_grant = \"yes\"\n",
    )
    .unwrap();
    let home = tempfile::tempdir().unwrap();
    let grants = tempfile::tempdir().unwrap();
    let grant = write_grant(grants.path(), &head(dir.path()), now() + 600);
    let out = full(dir.path(), home.path(), true, Some(&grant));
    let text = text(&out);
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(text.contains("gate grant check refused"), "{text}");
    assert!(text.contains("must be true or false"), "{text}");
    assert!(!dir.path().join("ran.txt").exists(), "a target ran: {text}");
}
