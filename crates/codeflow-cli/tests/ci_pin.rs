//! The scaffolded CI binary pin (SPC-013 R-113) and the enforcing job on
//! `pull_request_target`: the install step verifies the target-pinned release
//! against its published `sha256.sum` and fails closed, every copy of the
//! step is the same script, and a pull request that edits the workflow, the
//! pin and the policy changes neither the enforcing job's pinned version nor
//! its verdict.
//!
//! The install script is executed from the shipped YAML against a local
//! `file://` release, so the test runs the exact bytes adopters receive.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const CI: &str = include_str!("../../../assets/base/ci/codeflow-ci.yml");
const POLICY: &str = include_str!("../../../assets/base/ci/codeflow-policy.yml");
const REGISTRY: &str = include_str!("../../../assets/base/ci/codeflow-registry.yml");
/// This repository's copy, which adds the `trusted: release impact` job.
const OWN_POLICY: &str = include_str!("../../../.github/workflows/codeflow-policy.yml");
const ASSET: &str = "codeflow-cli-x86_64-unknown-linux-gnu";

/// The `run:` script of every step whose name starts with `prefix`: the
/// block of a `run: |`, or the inline command.
fn run_blocks(workflow: &str, prefix: &str) -> Vec<String> {
    let lines: Vec<&str> = workflow.lines().collect();
    let mut blocks = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let Some(name) = line.trim_start().strip_prefix("- name: ") else {
            continue;
        };
        if !name.starts_with(prefix) {
            continue;
        }
        let step_end = lines[i + 1..]
            .iter()
            .position(|l| l.trim_start().starts_with("- "))
            .map_or(lines.len(), |p| i + 1 + p);
        let Some(run) = (i + 1..step_end).find(|&j| lines[j].trim_start().starts_with("run:"))
        else {
            continue;
        };
        let inline = lines[run].trim_start().trim_start_matches("run:").trim();
        if inline != "|" {
            blocks.push(format!("{inline}\n"));
            continue;
        }
        let indent = lines[run].len() - lines[run].trim_start().len() + 2;
        let body: Vec<String> = lines[run + 1..step_end]
            .iter()
            .take_while(|l| l.trim().is_empty() || l.len() - l.trim_start().len() >= indent)
            .map(|l| l.get(indent..).unwrap_or("").to_string())
            .collect();
        blocks.push(body.join("\n").trim_end().to_string() + "\n");
    }
    blocks
}

fn install_script(workflow: &str) -> String {
    run_blocks(workflow, "Install codeflow")
        .into_iter()
        .next()
        .expect("install step")
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("CODEFLOW_INTEGRATE_TOKEN", "test")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn sha256(path: &Path) -> String {
    let out = Command::new("shasum")
        .args(["-a", "256"])
        .arg(path)
        .output()
        .expect("shasum runs");
    String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .next()
        .unwrap()
        .to_string()
}

/// A local release for `version`: the archive holding a fake `codeflow`
/// that prints its version, and `sha256.sum` listing it.
fn publish(releases: &Path, version: &str) -> PathBuf {
    let dir = releases.join(format!("v{version}"));
    let stage = releases.join(format!("stage-{version}")).join(ASSET);
    std::fs::create_dir_all(&stage).unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    let bin = stage.join("codeflow");
    std::fs::write(&bin, format!("#!/bin/sh\necho \"codeflow {version}\"\n")).unwrap();
    Command::new("chmod").arg("755").arg(&bin).status().unwrap();
    let archive = dir.join(format!("{ASSET}.tar.xz"));
    let status = Command::new("tar")
        .arg("-cJf")
        .arg(&archive)
        .arg("-C")
        .arg(stage.parent().unwrap())
        .arg(ASSET)
        .status()
        .unwrap();
    assert!(status.success());
    std::fs::write(
        dir.join("sha256.sum"),
        format!(
            "{}  {ASSET}.tar.xz\n0000  codeflow-cli-installer.sh\n",
            sha256(&archive)
        ),
    )
    .unwrap();
    dir
}

fn project_toml(version: &str) -> String {
    format!(
        "schema_version = 1\ntier = \"minimal\"\nscaffold_version = \"{version}\"\nstack = \"unset\"\nareas = [\"core\"]\npolicy_armed = true\ngit_hooks = \"unwired\"\npermission_preset = \"default\"\n"
    )
}

/// A repository whose `main` pins `version`.
fn repo(dir: &Path, version: &str) {
    git(dir, &["init", "-b", "main"]);
    git(dir, &["config", "user.email", "t@example.com"]);
    git(dir, &["config", "user.name", "t"]);
    std::fs::create_dir_all(dir.join(".codeflow")).unwrap();
    std::fs::write(dir.join(".codeflow/project.toml"), project_toml(version)).unwrap();
    git(dir, &["add", "."]);
    git(dir, &["commit", "-m", "chore: init"]);
}

struct Install {
    out: Output,
    home: tempfile::TempDir,
    path_file: PathBuf,
}

impl Install {
    fn installed_version(&self) -> Option<String> {
        let bin = self.home.path().join(".codeflow/bin/codeflow");
        let out = Command::new(bin).output().ok()?;
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }
    fn stderr(&self) -> String {
        format!(
            "{}{}",
            String::from_utf8_lossy(&self.out.stdout),
            String::from_utf8_lossy(&self.out.stderr)
        )
    }
}

fn run_install(script: &str, repo: &Path, pin_ref: &str, releases: &Path) -> Install {
    run_install_with(script, repo, pin_ref, releases, &Runner::default())
}

/// What the runner adds to an install step's environment.
#[derive(Default)]
struct Runner<'a> {
    /// Directories put first on `PATH`.
    path: Option<&'a str>,
    /// The signal the interrupting `curl` sends.
    interrupt: Option<&'a str>,
    /// The runner's own temp directory.
    temp: Option<&'a Path>,
    /// The `curl` on `path` locks a folder inside the step's download
    /// folder, so the step's cleanup cannot remove it; the run then leaves
    /// exactly that download folder, which is unlocked afterwards.
    locks_its_folder: bool,
}

/// A directory the runner already had in a step's temporary directory. No
/// step created it, so no step may remove it.
const KEPT: &str = "tmp.kept-by-the-runner";

/// A temporary directory of its own for one step run, holding a directory
/// the step did not create.
fn step_temp(path: &Path) -> PathBuf {
    std::fs::create_dir_all(path.join(KEPT)).unwrap();
    std::fs::write(path.join(KEPT).join("note"), "kept\n").unwrap();
    path.to_path_buf()
}

/// Fail unless the step left `temp` as it found it (TSK-386): the
/// runner's own directory, unchanged, and nothing else.
fn assert_temp_as_found(temp: &Path, out: &Output) {
    let mut left: Vec<String> = std::fs::read_dir(temp)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    assert_eq!(
        left,
        [KEPT],
        "the step left these behind: {}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(temp.join(KEPT).join("note")).unwrap(),
        "kept\n"
    );
}

/// Run the install step as `runner` sets it up. Each run gets a `TMPDIR` of
/// its own, so nothing it leaves reaches the user's temporary directory, and
/// it must leave that directory as it found it.
fn run_install_with(
    script: &str,
    repo: &Path,
    pin_ref: &str,
    releases: &Path,
    runner: &Runner<'_>,
) -> Install {
    let home = tempfile::tempdir().unwrap();
    let path_file = home.path().join("github_path");
    std::fs::write(&path_file, "").unwrap();
    let temp = step_temp(&home.path().join("tmp"));
    let mut command = Command::new("bash");
    command
        .arg("-c")
        .arg(script)
        .current_dir(repo)
        .env("PIN_REF", pin_ref)
        .env(
            "CODEFLOW_RELEASE_URL",
            format!("file://{}", releases.display()),
        )
        .env("HOME", home.path())
        // The step prefers the runner's temp directory; a hosted run of
        // these tests must not hand it that of the job running them.
        .env_remove("RUNNER_TEMP")
        .env("TMPDIR", &temp)
        .env("GITHUB_PATH", &path_file)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null");
    if let Some(path) = runner.path {
        command.env("PATH", format!("{path}:{}", std::env::var("PATH").unwrap()));
    }
    if let Some(signal) = runner.interrupt {
        command.env("INTERRUPT", signal);
    }
    if let Some(runner_temp) = runner.temp {
        command.env("RUNNER_TEMP", runner_temp);
    }
    let out = command.output().expect("bash runs");
    if runner.locks_its_folder {
        let left: Vec<PathBuf> = std::fs::read_dir(&temp)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| !path.ends_with(KEPT))
            .collect();
        for folder in &left {
            Command::new("chmod")
                .args(["-R", "u+w"])
                .arg(folder)
                .status()
                .unwrap();
            std::fs::remove_dir_all(folder).unwrap();
        }
        assert_eq!(left.len(), 1, "the locked download folder stays");
    }
    assert_temp_as_found(&temp, &out);
    Install {
        out,
        home,
        path_file,
    }
}

#[test]
fn every_install_step_is_the_same_verified_script() {
    let mut blocks = run_blocks(CI, "Install codeflow");
    blocks.extend(run_blocks(CI, "Install candidate codeflow"));
    blocks.extend(run_blocks(POLICY, "Install codeflow"));
    blocks.extend(run_blocks(REGISTRY, "Install codeflow"));
    assert_eq!(
        blocks.len(),
        4,
        "gates, candidate, the verdict job and the registry check"
    );
    assert!(blocks.iter().all(|b| b == &blocks[0]));
    assert!(blocks[0].contains("sha256.sum"));
    for workflow in [CI, POLICY, REGISTRY] {
        assert!(!workflow.contains("PLACEHOLDER"));
    }
    // The enforcing job reads the pin from the authority checkout, and the
    // registry check from the event's own commit.
    assert!(POLICY.contains("PIN_REF: HEAD"));
    assert!(REGISTRY.contains("PIN_REF: HEAD"));
}

#[test]
fn pinned_install_verifies_the_release_and_fails_closed() {
    let script = install_script(POLICY);
    let dir = tempfile::tempdir().unwrap();
    let releases = dir.path().join("releases");
    let work = dir.path().join("repo");
    std::fs::create_dir_all(&work).unwrap();
    repo(&work, "1.2.3");
    let release = publish(&releases, "1.2.3");

    // A verified release installs and joins the PATH.
    let ok = run_install(&script, &work, "HEAD", &releases);
    assert!(ok.out.status.success(), "{}", ok.stderr());
    assert_eq!(ok.installed_version().as_deref(), Some("codeflow 1.2.3"));
    let path = std::fs::read_to_string(&ok.path_file).unwrap();
    assert!(path.contains(".codeflow/bin"), "{path}");

    // A tampered asset fails closed and installs nothing.
    let archive = release.join(format!("{ASSET}.tar.xz"));
    let original = std::fs::read(&archive).unwrap();
    let mut tampered = original.clone();
    tampered.extend_from_slice(b"tampered");
    std::fs::write(&archive, &tampered).unwrap();
    let bad = run_install(&script, &work, "HEAD", &releases);
    assert!(!bad.out.status.success());
    assert!(
        bad.stderr().contains("checksum mismatch"),
        "{}",
        bad.stderr()
    );
    assert!(bad.installed_version().is_none());
    std::fs::write(&archive, &original).unwrap();

    // A missing checksum file fails closed.
    let sums = release.join("sha256.sum");
    let listed = std::fs::read_to_string(&sums).unwrap();
    std::fs::remove_file(&sums).unwrap();
    let missing = run_install(&script, &work, "HEAD", &releases);
    assert!(!missing.out.status.success());
    assert!(
        missing.stderr().contains("no published checksum file"),
        "{}",
        missing.stderr()
    );
    assert!(missing.installed_version().is_none());

    // A checksum file without this asset fails closed.
    std::fs::write(&sums, "0000  codeflow-cli-installer.sh\n").unwrap();
    let unlisted = run_install(&script, &work, "HEAD", &releases);
    assert!(!unlisted.out.status.success());
    assert!(
        unlisted.stderr().contains("lists no checksum"),
        "{}",
        unlisted.stderr()
    );
    std::fs::write(&sums, listed).unwrap();

    // No pin fails closed.
    std::fs::write(work.join(".codeflow/project.toml"), "tier = \"minimal\"\n").unwrap();
    git(&work, &["commit", "-qam", "chore: drop the pin"]);
    let unpinned = run_install(&script, &work, "HEAD", &releases);
    assert!(!unpinned.out.status.success());
    assert!(
        unpinned.stderr().contains("no scaffold_version pinned"),
        "{}",
        unpinned.stderr()
    );
}

/// TSK-386: every copy of the install step removes its download directory
/// when the runner interrupts it, as `run_install_with` checks for every
/// passing and failing run too.
#[test]
fn an_interrupted_install_removes_its_download_directory() {
    let dir = tempfile::tempdir().unwrap();
    let releases = dir.path().join("releases");
    let work = dir.path().join("repo");
    std::fs::create_dir_all(&work).unwrap();
    repo(&work, "1.2.3");
    publish(&releases, "1.2.3");
    // A `curl` that records where it was asked to write, then signals the
    // step's shell and itself, as a runner's cancellation reaches the whole
    // job, while the step downloads.
    let interrupting = dir.path().join("interrupting-bin");
    std::fs::create_dir_all(&interrupting).unwrap();
    std::fs::write(
        interrupting.join("curl"),
        "#!/bin/sh\necho \"$*\" >> \"$HOME/curl.log\"\nkill -\"$INTERRUPT\" \"$PPID\"\nkill -\"$INTERRUPT\" $$\n",
    )
    .unwrap();
    Command::new("chmod")
        .arg("755")
        .arg(interrupting.join("curl"))
        .status()
        .unwrap();
    let path = interrupting.display().to_string();
    let mut steps = run_blocks(CI, "Install codeflow");
    steps.extend(run_blocks(CI, "Install candidate codeflow"));
    steps.extend(run_blocks(POLICY, "Install codeflow"));
    for step in &steps {
        for signal in ["HUP", "INT", "TERM"] {
            let runner = Runner {
                path: Some(&path),
                interrupt: Some(signal),
                ..Runner::default()
            };
            let stopped = run_install_with(step, &work, "HEAD", &releases, &runner);
            assert!(
                !stopped.out.status.success(),
                "{signal}: {}",
                stopped.stderr()
            );
            assert!(stopped.installed_version().is_none(), "{signal}");
            // The download went to the step's own `TMPDIR`, which macOS's
            // `mktemp -d` would ignore.
            let asked = std::fs::read_to_string(stopped.home.path().join("curl.log")).unwrap();
            let temp = stopped.home.path().join("tmp");
            assert!(
                asked.contains(&format!("{}/", temp.display())),
                "{signal}: {asked}"
            );
        }
        // On a runner the download goes to the runner's temp directory,
        // which the runner also empties after the job.
        let runner_temp = step_temp(&dir.path().join("runner-temp"));
        let runner = Runner {
            path: Some(&path),
            interrupt: Some("TERM"),
            temp: Some(&runner_temp),
            ..Runner::default()
        };
        let stopped = run_install_with(step, &work, "HEAD", &releases, &runner);
        assert!(!stopped.out.status.success(), "{}", stopped.stderr());
        assert_temp_as_found(&runner_temp, &stopped.out);
        let asked = std::fs::read_to_string(stopped.home.path().join("curl.log")).unwrap();
        assert!(
            asked.contains(&format!("{}/", runner_temp.display())),
            "{asked}"
        );
    }
}

/// TSK-386 review F-1: a download folder the step's cleanup cannot remove
/// does not change the step's status: an install that verifies stays 0 and
/// one that fails stays a failure.
#[test]
fn a_folder_the_install_cannot_remove_keeps_the_step_status() {
    let curl = Command::new("sh")
        .args(["-c", "command -v curl"])
        .output()
        .unwrap();
    let curl = String::from_utf8(curl.stdout).unwrap().trim().to_string();
    let dir = tempfile::tempdir().unwrap();
    let releases = dir.path().join("releases");
    let work = dir.path().join("repo");
    std::fs::create_dir_all(&work).unwrap();
    repo(&work, "1.2.3");
    let release = publish(&releases, "1.2.3");
    // A `curl` that locks a folder beside the file it writes, then
    // downloads.
    let locking = dir.path().join("locking-bin");
    std::fs::create_dir_all(&locking).unwrap();
    std::fs::write(
        locking.join("curl"),
        format!(
            "#!/bin/sh\nfor arg; do [ \"$previous\" = -o ] && out=$arg; previous=$arg; done\nlocked=\"$(dirname \"$out\")/locked\"\nif [ ! -d \"$locked\" ]; then mkdir \"$locked\"; : > \"$locked/file\"; chmod a-w \"$locked\"; fi\nexec '{curl}' \"$@\"\n"
        ),
    )
    .unwrap();
    Command::new("chmod")
        .arg("755")
        .arg(locking.join("curl"))
        .status()
        .unwrap();
    let path = locking.display().to_string();
    let runner = Runner {
        path: Some(&path),
        locks_its_folder: true,
        ..Runner::default()
    };
    let mut steps = run_blocks(CI, "Install codeflow");
    steps.extend(run_blocks(CI, "Install candidate codeflow"));
    steps.extend(run_blocks(POLICY, "Install codeflow"));
    let archive = release.join(format!("{ASSET}.tar.xz"));
    let original = std::fs::read(&archive).unwrap();
    for step in &steps {
        let ok = run_install_with(step, &work, "HEAD", &releases, &runner);
        assert_eq!(ok.out.status.code(), Some(0), "{}", ok.stderr());
        std::fs::write(&archive, b"tampered").unwrap();
        let bad = run_install_with(step, &work, "HEAD", &releases, &runner);
        assert_eq!(bad.out.status.code(), Some(1), "{}", bad.stderr());
        assert!(
            bad.stderr().contains("checksum mismatch"),
            "{}",
            bad.stderr()
        );
        std::fs::write(&archive, &original).unwrap();
    }
}

/// `project_toml(version)` with a `[scaffold_sha256]` table naming
/// `table_version` and, when given, the Linux archive's digest.
fn pinned_state(version: &str, table_version: &str, digest: Option<&str>) -> String {
    let entry = digest.map_or_else(String::new, |d| {
        format!("x86_64-unknown-linux-gnu = \"{d}\"\n")
    });
    format!(
        "{}\n[scaffold_sha256]\nversion = \"{table_version}\"\n{entry}",
        project_toml(version)
    )
}

fn set_state(work: &Path, state: &str, message: &str) {
    std::fs::write(work.join(".codeflow/project.toml"), state).unwrap();
    git(work, &["commit", "-qam", message]);
}

/// sathyassn/codeflow#47: a digest pinned beside the version in the target's
/// state is the one the archive must have, whatever the release's own
/// `sha256.sum` says; a table for another version or without this triple
/// fails closed.
#[test]
fn a_pinned_release_digest_is_required_whatever_sha256_sum_says() {
    for (workflow, prefix) in [
        (POLICY, "Install codeflow"),
        (CI, "Install codeflow"),
        (CI, "Install candidate codeflow"),
    ] {
        let script = run_blocks(workflow, prefix).remove(0);
        let dir = tempfile::tempdir().unwrap();
        let releases = dir.path().join("releases");
        let work = dir.path().join("repo");
        std::fs::create_dir_all(&work).unwrap();
        repo(&work, "1.2.3");
        let release = publish(&releases, "1.2.3");
        let archive = release.join(format!("{ASSET}.tar.xz"));
        let reviewed = sha256(&archive);

        // The reviewed digest: installed, and the output names both checks.
        set_state(
            &work,
            &pinned_state("1.2.3", "1.2.3", Some(&reviewed)),
            "chore: pin the digest",
        );
        let ok = run_install(&script, &work, "HEAD", &releases);
        assert!(ok.out.status.success(), "{prefix}: {}", ok.stderr());
        assert_eq!(ok.installed_version().as_deref(), Some("codeflow 1.2.3"));
        assert!(
            ok.stderr().contains(
                "verified against the digest pinned in .codeflow/project.toml and sha256.sum"
            ),
            "{}",
            ok.stderr()
        );
        assert!(!ok.stderr().contains("::warning::"), "{}", ok.stderr());

        // A replaced archive with a matching replaced sha256.sum: refused.
        let original = std::fs::read(&archive).unwrap();
        let listed = std::fs::read_to_string(release.join("sha256.sum")).unwrap();
        let mut replaced = original.clone();
        replaced.extend_from_slice(b"replaced");
        std::fs::write(&archive, &replaced).unwrap();
        std::fs::write(
            release.join("sha256.sum"),
            format!("{}  {ASSET}.tar.xz\n", sha256(&archive)),
        )
        .unwrap();
        let swapped = run_install(&script, &work, "HEAD", &releases);
        assert!(!swapped.out.status.success(), "{prefix}");
        assert!(
            swapped
                .stderr()
                .contains("does not match the digest pinned in .codeflow/project.toml"),
            "{}",
            swapped.stderr()
        );
        assert!(swapped.installed_version().is_none());
        std::fs::write(&archive, &original).unwrap();
        std::fs::write(release.join("sha256.sum"), &listed).unwrap();

        // A table left from another version fails closed and names the fix.
        set_state(
            &work,
            &pinned_state("1.2.3", "1.2.2", Some(&reviewed)),
            "chore: stale digest",
        );
        let stale = run_install(&script, &work, "HEAD", &releases);
        assert!(!stale.out.status.success(), "{prefix}");
        assert!(
            stale
                .stderr()
                .contains("pins the digests of codeflow 1.2.2, not 1.2.3"),
            "{}",
            stale.stderr()
        );
        assert!(
            stale.stderr().contains("codeflow update --pin 1.2.3"),
            "{}",
            stale.stderr()
        );
        assert!(stale.installed_version().is_none());

        // A table without this triple fails closed.
        set_state(
            &work,
            &pinned_state("1.2.3", "1.2.3", None),
            "chore: no linux digest",
        );
        let missing = run_install(&script, &work, "HEAD", &releases);
        assert!(!missing.out.status.success(), "{prefix}");
        assert!(
            missing
                .stderr()
                .contains("lists no digest for x86_64-unknown-linux-gnu"),
            "{}",
            missing.stderr()
        );
        assert!(missing.installed_version().is_none());
    }
}

/// A digest table written in a form the installers do not read, or declared
/// or keyed twice, fails closed, even with a replaced archive and a matching
/// replaced `sha256.sum`: it never reads as absent.
#[test]
fn an_unread_digest_table_fails_closed_against_a_replaced_release() {
    for (workflow, prefix) in [
        (POLICY, "Install codeflow"),
        (CI, "Install codeflow"),
        (CI, "Install candidate codeflow"),
    ] {
        let script = run_blocks(workflow, prefix).remove(0);
        let dir = tempfile::tempdir().unwrap();
        let releases = dir.path().join("releases");
        let work = dir.path().join("repo");
        std::fs::create_dir_all(&work).unwrap();
        repo(&work, "1.2.3");
        let release = publish(&releases, "1.2.3");
        let archive = release.join(format!("{ASSET}.tar.xz"));
        let reviewed = sha256(&archive);
        let mut replaced = std::fs::read(&archive).unwrap();
        replaced.extend_from_slice(b"replaced");
        std::fs::write(&archive, &replaced).unwrap();
        std::fs::write(
            release.join("sha256.sum"),
            format!("{}  {ASSET}.tar.xz\n", sha256(&archive)),
        )
        .unwrap();
        for (state, reason) in unread_tables(&reviewed) {
            set_state(&work, &state, "chore: another table form");
            let refused = run_install(&script, &work, "HEAD", &releases);
            assert!(!refused.out.status.success(), "{prefix}: {state}");
            assert!(
                refused.stderr().contains(&format!(
                    "the [scaffold_sha256] table in .codeflow/project.toml at HEAD {reason}"
                )),
                "{prefix}: {state}: {}",
                refused.stderr()
            );
            assert!(refused.installed_version().is_none());
        }
    }
}

/// States whose digest table the installers refuse to read, each with the
/// reason they give.
fn unread_tables(digest: &str) -> Vec<(String, String)> {
    let form = "is written in a form the CI installers do not read".to_string();
    let start =
        "may be hidden by a line that starts with a character the CI installers do not read"
            .to_string();
    let base = project_toml("1.2.3");
    let table = pinned_state("1.2.3", "1.2.3", Some(digest));
    vec![
        (
            format!("{base}\nscaffold_sha256 = {{ version = \"1.2.3\", x86_64-unknown-linux-gnu = \"{digest}\" }}\n"),
            form.clone(),
        ),
        (
            format!("{base}\n[\"scaffold_sha256\"]\nversion = \"1.2.3\"\nx86_64-unknown-linux-gnu = \"{digest}\"\n"),
            form.clone(),
        ),
        (
            format!("{base}\nscaffold_sha256.version = \"1.2.3\"\nscaffold_sha256.x86_64-unknown-linux-gnu = \"{digest}\"\n"),
            form,
        ),
        (
            format!("{table}[other]\n[scaffold_sha256]\n"),
            "is declared twice".to_string(),
        ),
        (
            format!("{table}x86_64-unknown-linux-gnu = \"{digest}\"\n"),
            "lists x86_64-unknown-linux-gnu twice".to_string(),
        ),
        (
            format!("{base}\n[\"\\u0073caffold_sha256\"]\nversion = \"1.2.3\"\nx86_64-unknown-linux-gnu = \"{digest}\"\n"),
            "may be hidden behind an escaped key".to_string(),
        ),
        (
            format!("{base}\n\"\\u0073caffold_sha256\" = {{ version = \"1.2.3\", x86_64-unknown-linux-gnu = \"{digest}\" }}\n"),
            "may be hidden behind an escaped key".to_string(),
        ),
        // A multi-line string whose line reads as the entry, beside a real
        // entry the reader would not see.
        (
            format!("{base}\n[scaffold_sha256]\nversion = \"1.2.3\"\nnotes = '''\nx86_64-unknown-linux-gnu = \"{digest}\"\n'''\n'x86_64-unknown-linux-gnu' = \"{digest}\"\n"),
            "may be hidden by a multi-line string".to_string(),
        ),
        (
            format!("{table}'x86_64-unknown-linux-gnu' = \"{digest}\"\n"),
            "holds a line other than key = \"value\"".to_string(),
        ),
        // An invisible first character hides the header from a byte reader.
        (
            format!("{base}\n\u{a0}[scaffold_sha256]\nversion = \"1.2.3\"\nx86_64-unknown-linux-gnu = \"{digest}\"\n"),
            start.clone(),
        ),
        (
            format!("{base}\n\u{2003}[scaffold_sha256]\nversion = \"1.2.3\"\nx86_64-unknown-linux-gnu = \"{digest}\"\n"),
            start.clone(),
        ),
        (
            format!("{base}\n\0[scaffold_sha256]\nversion = \"1.2.3\"\nx86_64-unknown-linux-gnu = \"{digest}\"\n"),
            "may be hidden by a control character".to_string(),
        ),
        (
            format!("{base}\n[scaffold_sha\x00256]\nversion = \"1.2.3\"\nx86_64-unknown-linux-gnu = \"{digest}\"\n"),
            "may be hidden by a control character".to_string(),
        ),
        (
            format!("{base}\n[scaffold_sha\u{200b}256]\nversion = \"1.2.3\"\nx86_64-unknown-linux-gnu = \"{digest}\"\n"),
            "may be hidden behind a name with a character outside printable ASCII".to_string(),
        ),
        (
            format!("{base}\n[scaffold_sha256]\rversion = \"1.2.3\"\rx86_64-unknown-linux-gnu = \"{digest}\"\r"),
            "may be hidden by a carriage return inside a line".to_string(),
        ),
        (
            format!("\u{feff}[scaffold_sha256]\nversion = \"1.2.3\"\nx86_64-unknown-linux-gnu = \"{digest}\"\n{base}"),
            start,
        ),
    ]
}

/// Values and trailing comments that name the table are not declarations:
/// with no table the install warns and checks `sha256.sum`, and a pinned
/// table with such a comment is still enforced.
#[test]
fn comments_and_values_naming_the_table_are_not_declarations() {
    let script = install_script(POLICY);
    let dir = tempfile::tempdir().unwrap();
    let releases = dir.path().join("releases");
    let work = dir.path().join("repo");
    std::fs::create_dir_all(&work).unwrap();
    repo(&work, "1.2.3");
    let release = publish(&releases, "1.2.3");
    let reviewed = sha256(&release.join(format!("{ASSET}.tar.xz")));

    set_state(
        &work,
        &format!(
            "{}\n[notes] # scaffold_sha256 lands later\ntext = \"scaffold_sha256\" # scaffold_sha256\n",
            project_toml("1.2.3")
        ),
        "chore: notes naming the table",
    );
    let unpinned = run_install(&script, &work, "HEAD", &releases);
    assert!(unpinned.out.status.success(), "{}", unpinned.stderr());
    assert!(
        unpinned
            .stderr()
            .contains("::warning::no release digest is pinned"),
        "{}",
        unpinned.stderr()
    );

    set_state(
        &work,
        &format!(
            "{}\n[scaffold_sha256] # reviewed\nversion = \"1.2.3\" # scaffold_sha256 for 1.2.3\nx86_64-unknown-linux-gnu = \"{reviewed}\"\n",
            project_toml("1.2.3")
        ),
        "chore: a commented table",
    );
    let pinned = run_install(&script, &work, "HEAD", &releases);
    assert!(pinned.out.status.success(), "{}", pinned.stderr());
    assert!(
        pinned.stderr().contains(
            "verified against the digest pinned in .codeflow/project.toml and sha256.sum"
        ),
        "{}",
        pinned.stderr()
    );
}

/// The state `codeflow update --pin` writes is one the installers read: a
/// project value that needs more than one line, or both quote kinds, is
/// written as an escaped one-line string, never a multi-line string the
/// installers refuse, and doctor finds nothing CI would refuse. A pin also
/// rewrites a multi-line string written by hand, which is the remedy doctor
/// and the installers name.
#[test]
fn a_state_codeflow_writes_is_one_the_installers_read() {
    let script = install_script(POLICY);
    let dir = tempfile::tempdir().unwrap();
    let releases = dir.path().join("releases");
    let work = dir.path().join("repo");
    std::fs::create_dir_all(&work).unwrap();
    repo(&work, "1.2.3");
    let workflows = work.join(".github/workflows");
    std::fs::create_dir_all(&workflows).unwrap();
    std::fs::write(workflows.join("codeflow-ci.yml"), CI).unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-qm", "ci: the managed workflow"]);
    let release = publish(&releases, "1.2.3");
    let mut sums = std::fs::read_to_string(release.join("sha256.sum")).unwrap();
    for triple in ["aarch64-apple-darwin", "x86_64-apple-darwin"] {
        let archive = release.join(format!("codeflow-cli-{triple}.tar.xz"));
        std::fs::write(&archive, format!("{triple}\n")).unwrap();
        sums.push_str(&sha256(&archive));
        sums.push_str("  codeflow-cli-");
        sums.push_str(triple);
        sums.push_str(".tar.xz\n");
    }
    std::fs::write(release.join("sha256.sum"), sums).unwrap();
    set_state(
        &work,
        &format!(
            "{}note = \"first line\\nsecond line\"\nquoted = \"it's \\\"both\\\"\"\npoem = \"\"\"\nline one\nline two\"\"\"\npath = \"C:\\\\Users\\\\O'Brien\"\nlist = [\"first line\\nx = 1\", \"ok\"]\n\n[notes]\ntext = \"a\\r\\nb '''\"\n",
            project_toml("1.2.3")
        ),
        "chore: values that need more than one line",
    );

    let codeflow = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_codeflow"))
            .args(args)
            .current_dir(&work)
            .env("CODEFLOW_HOME", dir.path().join("home"))
            .env(
                "CODEFLOW_RELEASE_URL",
                format!("file://{}", releases.display()),
            )
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .env_remove("GIT_DIR")
            .output()
            .unwrap()
    };
    let said = |out: &Output| {
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    };
    // A multi-line string written by hand is refused, and doctor names the
    // pin as the remedy.
    let refused = run_install(&script, &work, "HEAD", &releases);
    assert_eq!(refused.out.status.code(), Some(1), "{}", refused.stderr());
    assert!(
        refused
            .stderr()
            .contains("may be hidden by a multi-line string"),
        "{}",
        refused.stderr()
    );
    let before = codeflow(&["doctor", "--check", "ci-perimeter"]);
    assert!(said(&before).contains("fails closed"), "{}", said(&before));

    let pin = codeflow(&["update", "--pin", "1.2.3"]);
    assert!(pin.status.success(), "{}", said(&pin));
    let state = std::fs::read_to_string(work.join(".codeflow/project.toml")).unwrap();
    assert!(
        !state.contains("\"\"\"") && !state.contains("'''"),
        "{state}"
    );
    let parsed: toml::Table = toml::from_str(&state).unwrap();
    assert_eq!(parsed["note"].as_str(), Some("first line\nsecond line"));
    assert_eq!(parsed["quoted"].as_str(), Some("it's \"both\""));
    assert_eq!(parsed["notes"]["text"].as_str(), Some("a\r\nb '''"));
    assert_eq!(parsed["poem"].as_str(), Some("line one\nline two"));
    assert_eq!(parsed["path"].as_str(), Some("C:\\Users\\O'Brien"));
    assert_eq!(
        parsed["list"],
        toml::Value::Array(vec!["first line\nx = 1".into(), "ok".into()])
    );
    git(&work, &["commit", "-qam", "chore: pin 1.2.3"]);

    let install = run_install(&script, &work, "HEAD", &releases);
    assert!(install.out.status.success(), "{}", install.stderr());
    assert!(
        install.stderr().contains(
            "verified against the digest pinned in .codeflow/project.toml and sha256.sum"
        ),
        "{}",
        install.stderr()
    );
    let doctor = codeflow(&["doctor", "--check", "ci-perimeter"]);
    assert!(
        said(&doctor).contains("the release digests pinned in .codeflow/project.toml")
            && !said(&doctor).contains("fails closed"),
        "{}",
        said(&doctor)
    );
}

/// sathyassn/codeflow#47: with no digest pinned the release's `sha256.sum`
/// stays the check, and the job says so as a warning.
#[test]
fn without_a_pinned_digest_the_install_warns_and_checks_sha256_sum() {
    let script = install_script(POLICY);
    let dir = tempfile::tempdir().unwrap();
    let releases = dir.path().join("releases");
    let work = dir.path().join("repo");
    std::fs::create_dir_all(&work).unwrap();
    repo(&work, "1.2.3");
    publish(&releases, "1.2.3");
    let ok = run_install(&script, &work, "HEAD", &releases);
    assert!(ok.out.status.success(), "{}", ok.stderr());
    assert!(
        ok.stderr()
            .contains("::warning::no release digest is pinned in .codeflow/project.toml"),
        "{}",
        ok.stderr()
    );
    assert!(
        ok.stderr().contains("codeflow update --pin 1.2.3"),
        "{}",
        ok.stderr()
    );
    assert!(
        ok.stderr()
            .contains("codeflow 1.2.3 installed and verified against sha256.sum"),
        "{}",
        ok.stderr()
    );
}

/// Run the gates job's `codeflow test` step in `repo` with a logging
/// `codeflow` first on PATH. Returns the output and the log.
fn run_test_step(repo: &Path) -> (Output, String) {
    run_test_step_on(repo, None, &[])
}

/// The logging `codeflow` ends a gate run with `GATE_EXIT` and answers the
/// question whether a mode would run a target with `WOULD_RUN`, both 0 when
/// unset, and with the text `WOULD_SAY` on stderr. It logs gate runs only.
fn run_test_step_on(repo: &Path, event: Option<&str>, env: &[(&str, &str)]) -> (Output, String) {
    let program = "case \"$*\" in *--would-run*) echo \"${WOULD_SAY:-}\" >&2; exit \"${WOULD_RUN:-0}\" ;; esac\n\
                   echo \"codeflow $* HOOK_VALUE=${HOOK_VALUE:-unset} PWD=$(pwd)\" >> \"$LOG\"\n\
                   exit \"${GATE_EXIT:-0}\"\n";
    run_test_step_with(repo, event, env, program)
}

/// Run the step with `program`, the lines of a shell script, as `codeflow`.
fn run_test_step_with(
    repo: &Path,
    event: Option<&str>,
    env: &[(&str, &str)],
    program: &str,
) -> (Output, String) {
    let script = run_blocks(CI, "codeflow test").remove(0);
    let bin = repo.parent().unwrap().join("fake-bin");
    std::fs::create_dir_all(&bin).unwrap();
    let log = repo.parent().unwrap().join("calls.log");
    let _ = std::fs::remove_file(&log);
    std::fs::write(bin.join("codeflow"), format!("#!/bin/sh\n{program}")).unwrap();
    Command::new("chmod")
        .arg("755")
        .arg(bin.join("codeflow"))
        .status()
        .unwrap();
    let out = Command::new("bash")
        .args(["--noprofile", "--norc", "-eo", "pipefail", "-c", &script])
        .current_dir(repo)
        .env(
            "PATH",
            format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()),
        )
        .env("LOG", &log)
        .env("EVENT", event.unwrap_or_default())
        .envs(env.iter().copied())
        .output()
        .unwrap();
    (out, std::fs::read_to_string(&log).unwrap_or_default())
}

/// The step passes only when `codeflow test` ran to its end and passed,
/// whatever the setup hook does at its own end: a hook that exits 0, that
/// replaces the shell, or that writes the word of a passed run into a file of
/// the step fails it. The exit code of the step is the gate's own, also when
/// the hook set a trap that exits 0.
#[test]
fn the_step_passes_only_after_the_test_gate_passed() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("repo");
    std::fs::create_dir_all(work.join(".codeflow")).unwrap();
    // Every file name the step keeps in a variable of its own.
    let forged = "for name in $(compgen -v codeflow_); do\n\
                  [ -f \"${!name}\" ] && [ \"${!name}\" != \"$codeflow_bin\" ] && echo passed >>\"${!name}\"\n\
                  done\nexit 0\n";
    for (hook, gate, code, runs) in [
        (forged, "0", 1, 0),
        (forged, "3", 1, 0),
        ("true\n", "0", 0, 1),
        ("true\n", "3", 3, 1),
        ("trap 'true' EXIT\n", "0", 0, 1),
        ("trap 'true' EXIT\n", "3", 3, 1),
        ("trap 'true' EXIT\nexit 0\n", "0", 1, 0),
        ("exec true\n", "0", 1, 0),
        ("trap 'exit 0' EXIT\n", "0", 0, 1),
        ("trap 'exit 0' EXIT\n", "3", 3, 1),
    ] {
        std::fs::write(work.join(".codeflow/ci-setup.sh"), hook).unwrap();
        let (out, log) = run_test_step_on(&work, Some("push"), &[("GATE_EXIT", gate)]);
        assert_eq!(out.status.code(), Some(code), "{hook:?}, {gate}: {out:?}");
        assert_eq!(log.lines().count(), runs, "{hook:?}, {gate}: {log}");
        let ended = String::from_utf8_lossy(&out.stdout)
            .contains("so codeflow test did not start; a project setup hook must not exit");
        assert_eq!(ended, code == 1, "{hook:?}, {gate}: {out:?}");
    }
}

/// sathyassn/codeflow#46: the gates job sources a project-owned setup hook
/// between the install and `codeflow test`, so what it exports reaches the
/// test gate; a failing hook fails the step, and without one the test gate
/// runs as before.
#[test]
fn the_gates_job_sources_the_project_setup_hook_before_the_test_gate() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("repo");
    std::fs::create_dir_all(work.join(".codeflow")).unwrap();
    let root = work.canonicalize().unwrap();

    let (out, log) = run_test_step(&work);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        log.trim(),
        format!(
            "codeflow test --strict --mode full HOOK_VALUE=unset PWD={}",
            root.display()
        )
    );

    // The hook runs first, its export reaches the gate, and a `cd` in it
    // does not move the gate.
    std::fs::write(
        work.join(".codeflow/ci-setup.sh"),
        "echo hook >> \"$LOG\"\nexport HOOK_VALUE=set\ncd /\n",
    )
    .unwrap();
    let (out, log) = run_test_step(&work);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        log.lines().collect::<Vec<_>>(),
        vec![
            "hook".to_string(),
            format!(
                "codeflow test --strict --mode full HOOK_VALUE=set PWD={}",
                root.display()
            )
        ]
    );

    // A failing hook fails the step before the gate runs.
    std::fs::write(
        work.join(".codeflow/ci-setup.sh"),
        "echo hook >> \"$LOG\"\nfalse\n",
    )
    .unwrap();
    let (out, log) = run_test_step(&work);
    assert!(!out.status.success(), "{out:?}");
    assert_eq!(log.trim(), "hook");

    // sathyassn/codeflow#81: the hook cannot move what the gate calls. A
    // `codeflow` function, a `codeflow` earlier on PATH and `set +e` leave
    // the real gate running, and reassigning the binary fails the step.
    let decoy = dir.path().join("decoy");
    std::fs::create_dir_all(&decoy).unwrap();
    std::fs::write(
        decoy.join("codeflow"),
        "#!/bin/sh\necho decoy >> \"$LOG\"\n",
    )
    .unwrap();
    Command::new("chmod")
        .arg("755")
        .arg(decoy.join("codeflow"))
        .status()
        .unwrap();
    std::fs::write(
        work.join(".codeflow/ci-setup.sh"),
        format!(
            "set +e\nexport PATH='{}':\"$PATH\"\ncodeflow() {{ echo skipped >> \"$LOG\"; }}\n",
            decoy.display()
        ),
    )
    .unwrap();
    let (out, log) = run_test_step(&work);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        log.trim(),
        format!(
            "codeflow test --strict --mode full HOOK_VALUE=unset PWD={}",
            root.display()
        )
    );
    std::fs::write(
        work.join(".codeflow/ci-setup.sh"),
        format!("codeflow_bin='{}'\n", decoy.join("codeflow").display()),
    )
    .unwrap();
    let (out, log) = run_test_step(&work);
    assert!(!out.status.success(), "{out:?}");
    assert_eq!(log.trim(), "");

    // A hook that exits, even with status 0, fails the step: the gate
    // never ran.
    std::fs::write(work.join(".codeflow/ci-setup.sh"), "exit 0\n").unwrap();
    let (out, log) = run_test_step(&work);
    assert!(!out.status.success(), "{out:?}");
    assert_eq!(log.trim(), "");
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("so codeflow test did not start"),
        "{out:?}"
    );
}

/// A repository whose base commit holds `base_policy` (none when `None`)
/// and whose checked-out head holds `head_policy`; `suppression` names the
/// side (`"base"` or `"head"`) that adds an `osv-scanner.toml` beside the
/// lockfile; `"gitignore"` has the head ignore the lockfile and `"symlink"`
/// has it commit a link named `osv-scanner` to a `victim` file outside the
/// checkout. Returns the base SHA.
fn audit_repo(
    work: &Path,
    base_policy: Option<&str>,
    head_policy: &str,
    suppression: &str,
) -> String {
    std::fs::create_dir_all(work.join(".codeflow")).unwrap();
    git(work, &["init", "-q", "-b", "main"]);
    git(work, &["config", "user.email", "t@example.com"]);
    git(work, &["config", "user.name", "t"]);
    std::fs::write(work.join("Cargo.lock"), "# lock\n").unwrap();
    if let Some(policy) = base_policy {
        std::fs::write(work.join(".codeflow/policy.json"), policy).unwrap();
    }
    if suppression == "base" {
        std::fs::write(work.join("osv-scanner.toml"), "[[IgnoredVulns]]\n").unwrap();
    }
    git(work, &["add", "-A"]);
    git(work, &["commit", "-qm", "base"]);
    let base = git(work, &["rev-parse", "HEAD"]);
    std::fs::write(work.join(".codeflow/policy.json"), head_policy).unwrap();
    if suppression == "head" {
        std::fs::write(work.join("osv-scanner.toml"), "[[IgnoredVulns]]\n").unwrap();
    }
    if suppression == "gitignore" {
        std::fs::write(work.join(".gitignore"), "Cargo.lock\n").unwrap();
    }
    if suppression == "symlink" {
        std::os::unix::fs::symlink(
            work.parent().unwrap().join("victim"),
            work.join("osv-scanner"),
        )
        .unwrap();
    }
    git(work, &["add", "-A"]);
    git(work, &["commit", "-q", "--allow-empty", "-m", "head"]);
    base
}

/// The fake osv-scanner: it reports an advisory unless an `osv-scanner.toml`
/// sits beside the lockfile and, as osv-scanner does, skips a lockfile the
/// `.gitignore` names unless it runs with `--no-ignore`. An `osv-scanner.toml`
/// with an `id` covers only that advisory, and one that still carries a date
/// of this century is read as expired. `OSV_FAKE` is
/// `empty` or `broken` (both exit 128) and `OSV_FAKE_SOURCE` is the path the
/// advisory names. With `--format json` it prints a report on stdout, one
/// vulnerability per id in `OSV_FAKE_IDS` (default `GHSA-test`), and its
/// messages on stderr.
const FAKE_OSV_SCANNER: &str = r#"#!/bin/sh
case " $* " in *' --no-ignore '*) ;; *) if grep -qx Cargo.lock .gitignore 2>/dev/null; then echo 'No package sources found'; exit 128; fi ;; esac
case ${OSV_FAKE:-} in
  empty) echo 'No package sources found, --help for usage information.'; exit 128 ;;
  broken) echo 'Error during extraction: Cargo.lock: could not extract'; echo 'No package sources found, --help for usage information.'; exit 128 ;;
esac
ids=${OSV_FAKE_IDS:-GHSA-test}
left=
if [ -f osv-scanner.toml ] && ! grep -Eq '^(ignoreUntil|effectiveUntil) = 20' osv-scanner.toml; then
  if grep -q '^id = ' osv-scanner.toml; then
    for id in $ids; do grep -q "^id = .$id.$" osv-scanner.toml || left="$left $id"; done
  fi
  if [ -z "$left" ]; then echo suppressed; exit 0; fi
  ids=$left
fi
case " $* " in
  *' --format json '*)
    # as osv-scanner does with a JSON format: every log level goes to stderr
    # unless --verbosity error keeps only the errors
    case " $* " in *' --verbosity error '*) ;; *) echo 'Scanned 1 file' >&2 ;; esac
    if [ -n "${OSV_FAKE_LOG:-}" ]; then echo "$OSV_FAKE_LOG" >&2; fi
    printf '{"results":[{"source":{"path":"%s/%s","type":"lockfile"},"packages":[{"package":{"name":"demo","version":"1.0.0","ecosystem":"crates.io"},"vulnerabilities":[' "$PWD" "${OSV_FAKE_SOURCE:-Cargo.lock}"
    sep=
    for id in $ids; do
      printf '%s{"id":"%s","aliases":["CVE-%s"]}' "$sep" "$id" "$id"
      sep=,
    done
    printf ']}]}]}\n'
    exit 1 ;;
esac
echo "${left:-GHSA-test} advisory in ${OSV_FAKE_SOURCE:-Cargo.lock}"; exit 1
"#;

/// Run the security-review job's dependency audit step in `repo` with
/// `TRUSTED_SHA` set, a fake `curl` and `sha256sum`, and a fake
/// osv-scanner that reports an advisory unless an `osv-scanner.toml` sits
/// beside the lockfile and, as osv-scanner does, skips a lockfile the
/// `.gitignore` names unless it runs with `--no-ignore`. `fake` sets
/// `OSV_FAKE` (`empty` or `broken`, both exit 128) and `OSV_FAKE_SOURCE`
/// (the path the advisory names) for the fake scanner.
fn run_audit_step(repo: &Path, trusted: &str, fake: &[(&str, &str)]) -> Output {
    let script = run_blocks(CI, "dependency audit").remove(0);
    let bin = repo.parent().unwrap().join("audit-bin");
    std::fs::create_dir_all(&bin).unwrap();
    // The step downloads into the runner's temp directory and removes what
    // it made there; the system temp directory stays untouched (TSK-386).
    let runner_temp = step_temp(&repo.parent().unwrap().join("runner-temp"));
    let system_temp = step_temp(&repo.parent().unwrap().join("tmp"));
    let scanner = FAKE_OSV_SCANNER;
    let curl = format!(
        "#!/bin/sh\nwhile [ $# -gt 0 ]; do case $1 in -o) shift; printf '%s' \"{}\" > \"$1\";; esac; shift; done\n",
        scanner.replace('\\', "\\\\").replace('"', "\\\"").replace('$', "\\$")
    );
    for (name, text) in [
        ("curl", curl.as_str()),
        ("sha256sum", "#!/bin/sh\ncat >/dev/null\nexit 0\n"),
    ] {
        std::fs::write(bin.join(name), text).unwrap();
        Command::new("chmod")
            .arg("755")
            .arg(bin.join(name))
            .status()
            .unwrap();
    }
    let out = Command::new("bash")
        .args(["--noprofile", "--norc", "-eo", "pipefail", "-c", &script])
        .current_dir(repo)
        .env(
            "PATH",
            format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()),
        )
        .env("TRUSTED_SHA", trusted)
        .env("RUNNER_TEMP", &runner_temp)
        .env("TMPDIR", &system_temp)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .envs(fake.iter().copied())
        .output()
        .unwrap();
    assert_temp_as_found(&runner_temp, &out);
    assert_temp_as_found(&system_temp, &out);
    out
}

fn levels(security_review: &str, dep_audit: &str) -> String {
    format!(
        "{{\"git\": {{\"security_review\": \"{security_review}\", \"dep_audit\": \"{dep_audit}\"}}}}\n"
    )
}

/// sathyassn/codeflow#81: the dependency audit reads its levels from the
/// trusted commit, so a pull request that turns both keys off, deletes
/// them or adds its own suppression is still judged by the base, and a
/// base whose policy cannot be read fails the job instead of warning.
#[test]
fn the_security_review_reads_its_levels_and_suppressions_from_the_trusted_commit() {
    let run_with = |base: Option<&str>, head: &str, suppression: &str, fake: &[(&str, &str)]| {
        let dir = tempfile::tempdir().unwrap();
        let work = dir.path().join("repo");
        std::fs::create_dir_all(&work).unwrap();
        let trusted = audit_repo(&work, base, head, suppression);
        let out = run_audit_step(&work, &trusted, fake);
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.success(), text)
    };
    let run =
        |base: Option<&str>, head: &str, suppression: &str| run_with(base, head, suppression, &[]);
    let block = levels("warn", "block");

    // The head turns both keys off: the base's block still fails the job.
    let (ok, text) = run(Some(&block), &levels("off", "off"), "");
    assert!(!ok, "{text}");
    assert!(text.contains("dep_audit=block"), "{text}");
    assert!(!text.contains("skipping"), "{text}");

    // The head deletes the keys: the base still judges.
    let (ok, text) = run(Some(&block), "{\"git\": {}}\n", "");
    assert!(!ok, "{text}");

    // The head adds its own suppression: the base's (none) applies.
    let (ok, text) = run(Some(&block), &block, "head");
    assert!(!ok, "{text}");
    assert!(text.contains("GHSA-test"), "{text}");

    // The head hides its lockfile behind a `.gitignore`: it is still read.
    let (ok, text) = run(Some(&block), &block, "gitignore");
    assert!(!ok, "{text}");
    assert!(text.contains("GHSA-test"), "{text}");

    // A missing policy, a missing key or a value outside block, warn and
    // off fails closed whatever the head says.
    for base in [
        None,
        Some("{\"git\": {\"dep_audit\": \"block\"}}\n"),
        Some(levels("warn", "loud").as_str()),
        Some("not json\n"),
    ] {
        let (ok, text) = run(base, &levels("off", "off"), "");
        assert!(!ok, "{base:?}: {text}");
        assert!(text.contains("fails closed"), "{base:?}: {text}");
    }

    // A key missing from the base is set by hand: `codeflow update` keeps a
    // key that a policy from 3.0.0 or later deleted, so the error must not
    // send the adopter there.
    let (_, text) = run(
        Some("{\"git\": {\"dep_audit\": \"block\"}}\n"),
        &levels("off", "off"),
        "",
    );
    assert!(
        text.contains("git.security_review in .codeflow/policy.json")
            && text.contains("Set it to block, warn or off")
            && text.contains("does not restore a deleted key")
            && !text.contains("to add a missing key"),
        "{text}"
    );

    // The base's own levels still decide: warn reports, off skips, and a
    // suppression the base holds applies.
    let (ok, text) = run(Some(&levels("warn", "warn")), &block, "");
    assert!(ok, "{text}");
    assert!(text.contains("::warning::dependency advisories"), "{text}");
    let (ok, text) = run(Some(&levels("off", "off")), &block, "");
    assert!(ok, "{text}");
    assert!(text.contains("skipping"), "{text}");
    let (ok, text) = run(Some(&block), &block, "base");
    assert!(ok, "{text}");
    assert!(
        text.contains("suppressions from trusted commit: osv-scanner.toml"),
        "{text}"
    );

    // The verdict follows the scanner's exit status: an advisory whose path
    // reads like the no-lockfile message still fails under block, a scan
    // that finds no package sources passes, and one that could not read a
    // lockfile is a scan error.
    let (ok, text) = run_with(
        Some(&block),
        &block,
        "",
        &[("OSV_FAKE_SOURCE", "no lockfiles/Cargo.lock")],
    );
    assert!(!ok, "{text}");
    assert!(
        text.contains("GHSA-test advisory in no lockfiles/"),
        "{text}"
    );
    assert!(!text.contains("nothing to audit"), "{text}");
    let (ok, text) = run_with(Some(&block), &block, "", &[("OSV_FAKE", "empty")]);
    assert!(ok, "{text}");
    assert!(text.contains("nothing to audit"), "{text}");
    let (ok, text) = run_with(Some(&block), &block, "", &[("OSV_FAKE", "broken")]);
    assert!(!ok, "{text}");
    assert!(text.contains("exit 128"), "{text}");

    // The scanner downloads outside the checkout, so a link the change
    // commits at `osv-scanner` cannot redirect the write.
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("repo");
    std::fs::create_dir_all(&work).unwrap();
    let victim = dir.path().join("victim");
    std::fs::write(&victim, "keep\n").unwrap();
    let trusted = audit_repo(&work, Some(&block), &block, "symlink");
    let out = run_audit_step(&work, &trusted, &[]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("GHSA-test"), "{out:?}");
    assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep\n");
}

/// A repository with one lockfile whose base commit holds `policy` and
/// `base_files` and whose head commit adds or changes `head_files`. A file
/// whose text starts with `symlink:` is committed as a link to the rest.
/// Returns the base SHA.
fn exception_repo(
    work: &Path,
    policy: &str,
    base_files: &[(&str, &str)],
    head_files: &[(&str, &str)],
) -> String {
    git(work, &["init", "-q", "-b", "main"]);
    git(work, &["config", "user.email", "t@example.com"]);
    git(work, &["config", "user.name", "t"]);
    let put = |files: &[(&str, &str)]| {
        for (path, text) in files {
            let target = work.join(path);
            std::fs::create_dir_all(target.parent().unwrap()).unwrap();
            let _ = std::fs::remove_file(&target);
            match text.strip_prefix("symlink:") {
                Some(to) => std::os::unix::fs::symlink(to, &target).unwrap(),
                None => std::fs::write(&target, text).unwrap(),
            }
        }
    };
    std::fs::write(work.join("Cargo.lock"), "# lock\n").unwrap();
    put(&[(".codeflow/policy.json", policy)]);
    put(base_files);
    git(work, &["add", "-A"]);
    git(work, &["commit", "-qm", "base"]);
    let base = git(work, &["rev-parse", "HEAD"]);
    put(head_files);
    git(work, &["add", "-A"]);
    git(work, &["commit", "-q", "--allow-empty", "-m", "head"]);
    base
}

const HOOK: &str = ".codeflow/audit-exceptions.sh";
/// A hook that accepts each finding whose advisory id is a row of the
/// register, which it reads from the exported trusted commit.
const ACCEPTING_HOOK: &str = "awk -F'\\t' 'NR==FNR { ok[$1] = 1; next } ($1 in ok)' docs/register.txt \"$CODEFLOW_AUDIT_FINDINGS\"\n";

const REGISTER: (&str, &str) = ("docs/register.txt", "GHSA-a\nGHSA-b\n");
const ACCEPTING: (&str, &str) = (HOOK, ACCEPTING_HOOK);
const ONE: [(&str, &str); 1] = [("OSV_FAKE_IDS", "GHSA-a")];
const TWO: [(&str, &str); 1] = [("OSV_FAKE_IDS", "GHSA-a GHSA-c")];

/// Run the audit step at the `block` level on a repository whose base
/// holds `base` and whose head adds `head`; returns whether it passed and
/// its output.
fn run_exception_step(
    base: &[(&str, &str)],
    head: &[(&str, &str)],
    fake: &[(&str, &str)],
) -> (bool, String) {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("repo");
    std::fs::create_dir_all(&work).unwrap();
    let trusted = exception_repo(&work, &levels("warn", "block"), base, head);
    let out = run_audit_step(&work, &trusted, fake);
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.success(), text)
}

/// sathyassn/codeflow#149 AC-1: a project exception hook on the trusted
/// commit accepts findings from a trusted register, and the step passes
/// only when it accepts every finding.
#[test]
fn the_project_exception_hook_accepts_findings_from_the_trusted_commit() {
    let run = run_exception_step;
    let (register, accepting, one) = (REGISTER, ACCEPTING, ONE);

    // AC-1: every finding is a register row, so the step passes and lists
    // each accepted finding; the hook runs from the exported trusted commit.
    let (ok, text) = run(&[accepting, register], &[], &one);
    assert!(ok, "{text}");
    assert!(
        text.contains(
            "accepted by the project exception hook: GHSA-a\tdemo\t1.0.0\tcrates.io\tCargo.lock\tCVE-GHSA-a"
        ),
        "{text}"
    );
    assert!(
        text.contains("Every dependency advisory is accepted"),
        "{text}"
    );
    let (ok, text) = run(
        &[accepting, register],
        &[],
        &[("OSV_FAKE_IDS", "GHSA-a GHSA-b")],
    );
    assert!(ok, "{text}");
    assert!(
        text.contains("hook: GHSA-a\tdemo") && text.contains("hook: GHSA-b\tdemo"),
        "{text}"
    );
}

/// AC-1: findings the hook does not accept fail the step, and a hook that
/// fails or prints what is no finding accepts nothing.
#[test]
fn the_project_exception_hook_fails_the_step_for_findings_it_does_not_accept() {
    let run = run_exception_step;
    let (register, accepting, one, two) = (REGISTER, ACCEPTING, ONE, TWO);

    // AC-1: one finding the register lacks fails the step, which still
    // lists the accepted one and the one that is not accepted.
    let (ok, text) = run(&[accepting, register], &[], &two);
    assert!(!ok, "{text}");
    assert!(
        text.contains("accepted by the project exception hook: GHSA-a\t"),
        "{text}"
    );
    assert!(text.contains("not accepted: GHSA-c\t"), "{text}");
    assert!(!text.contains("Every dependency advisory"), "{text}");

    // osv-scanner exits 1 for advisories even when it logged an error, such
    // as a lockfile it could not read. The scan may be incomplete, so an
    // accepting hook is not run and the step fails.
    let (ok, text) = run(
        &[accepting, register],
        &[],
        &[
            ("OSV_FAKE_IDS", "GHSA-a"),
            (
                "OSV_FAKE_LOG",
                "Error during extraction: other/Cargo.lock: could not extract",
            ),
        ],
    );
    assert!(!ok, "{text}");
    assert!(text.contains("logged errors"), "{text}");
    assert!(text.contains("could not extract"), "{text}");
    assert!(
        !text.contains("accepted by the project exception hook"),
        "{text}"
    );

    // AC-1: a hook that accepts nothing, prints a line that is no finding,
    // or fails (even after printing a real finding) accepts nothing.
    for (hook, expect) in [
        ("exit 0\n", ""),
        ("echo 'GHSA-a'\n", ""),
        (
            "awk '{print}' \"$CODEFLOW_AUDIT_FINDINGS\"\nexit 3\n",
            "failed (exit 3)",
        ),
    ] {
        let (ok, text) = run(&[(HOOK, hook), register], &[], &one);
        assert!(!ok, "{hook}: {text}");
        assert!(text.contains("not accepted: GHSA-a\t"), "{hook}: {text}");
        assert!(text.contains(expect), "{hook}: {text}");
    }
}

/// AC-2: the hook and the register it reads come from the trusted commit,
/// so a pull request cannot accept its own findings.
#[test]
fn a_pull_request_cannot_accept_its_own_audit_findings() {
    let run = run_exception_step;
    let (register, accepting, one, two) = (REGISTER, ACCEPTING, ONE, TWO);

    // AC-2: a head that adds the hook and its register gets neither: the
    // trusted commit has none, so the audit fails and says why.
    let (ok, text) = run(&[], &[accepting, register], &one);
    assert!(!ok, "{text}");
    assert!(
        text.contains(
            "::notice::this change holds .codeflow/audit-exceptions.sh, but the trusted commit does not"
        ),
        "{text}"
    );
    assert!(
        !text.contains("accepted by the project exception hook"),
        "{text}"
    );

    // AC-2: a head that changes only the hook, or only the register, is
    // judged by the trusted commit's copies.
    let (ok, text) = run(&[(HOOK, "exit 0\n"), register], &[accepting], &one);
    assert!(!ok, "{text}");
    assert!(!text.contains("::notice::"), "{text}");
    let (ok, text) = run(
        &[accepting, register],
        &[("docs/register.txt", "GHSA-a\nGHSA-b\nGHSA-c\n")],
        &two,
    );
    assert!(!ok, "{text}");
    assert!(text.contains("not accepted: GHSA-c\t"), "{text}");
    // ... and a head that breaks the hook or empties the register cannot
    // take away the trusted commit's acceptance either.
    let (ok, text) = run(&[accepting, register], &[(HOOK, "exit 7\n")], &one);
    assert!(ok, "{text}");
    let (ok, text) = run(&[accepting, register], &[("docs/register.txt", "")], &one);
    assert!(ok, "{text}");
}

/// AC-3: the failure advice names the hook when the trusted commit holds it
/// and is the 3.1.0 text otherwise; the hook never judges a scan error.
#[test]
fn the_audit_failure_advice_names_the_hook_only_when_it_exists() {
    let run = run_exception_step;
    let (register, accepting, one) = (REGISTER, ACCEPTING, ONE);

    // AC-3: the failure advice names the hook when the trusted commit holds
    // it, and the v3.1.0 `osv-scanner.toml` route otherwise.
    let (ok, text) = run(&[(HOOK, "exit 0\n")], &[], &one);
    assert!(!ok, "{text}");
    assert!(
        text.contains("Triage, or accept a justified finding through the project exception hook .codeflow/audit-exceptions.sh."),
        "{text}"
    );
    assert!(
        !text.contains("osv-scanner.toml beside the lockfile"),
        "{text}"
    );
    let (ok, text) = run(&[], &[], &one);
    assert!(!ok, "{text}");
    assert!(
        text.contains("failing. Triage, or record a justified suppression in an osv-scanner.toml beside the lockfile.\n"),
        "{text}"
    );
    assert!(text.contains("GHSA-test advisory in Cargo.lock"), "{text}");
    assert!(!text.contains("exception hook"), "{text}");

    // The hook judges advisories only: a scan error is never accepted, and
    // a hook that is not a regular file on the trusted commit fails closed.
    let (ok, text) = run(&[accepting, register], &[], &[("OSV_FAKE", "broken")]);
    assert!(!ok, "{text}");
    assert!(
        !text.contains("accepted by the project exception hook"),
        "{text}"
    );
    let (ok, text) = run(&[(HOOK, "symlink:/etc/hostname")], &[], &one);
    assert!(!ok, "{text}");
    assert!(
        text.contains("is not a regular file; failing closed"),
        "{text}"
    );
}

/// A passed `ignoreUntil` does not stop the job: the entry still covers its
/// one advisory, and the step prints the line a person runs to open the task.
/// In a project that has the audit at `block`, as here, a new advisory, a
/// failed scan, a passed `effectiveUntil` of a whole package and an entry the
/// step cannot read surely still stop.
#[test]
fn a_passed_review_date_warns_and_a_new_advisory_still_stops_at_block() {
    let run = run_exception_step;
    let entry = |date: &str| format!("[[IgnoredVulns]]\nid = \"GHSA-a\"\n{date}\nreason = \"r\"\n");
    let opens = "::warning::the review date 2020-01-31 of the exception for GHSA-a has passed; the exception still applies. This job opens no task; a person runs this line to open the one to review it by 2020-02-14: codeflow task new --standalone-reason \"dependency exception past its review date\" \"Review the exception for GHSA-a by 2020-02-14\"";

    for date in [
        "ignoreUntil = 2020-01-31",
        "ignoreUntil = 2020-01-31 # triage again",
        "ignoreUntil = 2020-01-31T00:00:00Z",
    ] {
        let toml = entry(date);
        let (ok, text) = run(&[("osv-scanner.toml", &toml)], &[], &ONE);
        assert!(ok, "{date}: {text}");
        assert!(text.contains(opens), "{date}: {text}");
    }

    // A date that has not passed prints nothing.
    let toml = entry("ignoreUntil = 2999-01-31");
    let (ok, text) = run(&[("osv-scanner.toml", &toml)], &[], &ONE);
    assert!(ok, "{text}");
    assert!(!text.contains("review date"), "{text}");

    // The passed entry covers its own advisory only: a new one still stops.
    let toml = entry("ignoreUntil = 2020-01-31");
    let (ok, text) = run(&[("osv-scanner.toml", &toml)], &[], &TWO);
    assert!(!ok, "{text}");
    assert!(text.contains("GHSA-c advisory in"), "{text}");
    // ... and a scan that failed still stops.
    let (ok, text) = run(
        &[("osv-scanner.toml", &toml)],
        &[],
        &[("OSV_FAKE", "broken")],
    );
    assert!(!ok, "{text}");

    // The head cannot bring its own passed entry: the trusted commit has none.
    let (ok, text) = run(&[], &[("osv-scanner.toml", &toml)], &ONE);
    assert!(!ok, "{text}");
    assert!(!text.contains("review date"), "{text}");

    // Left to osv-scanner, which ends them: a whole package's date, and an
    // entry whose id or date the step cannot read surely.
    for toml in [
        "[[PackageOverrides]]\nname = \"demo\"\nignore = true\neffectiveUntil = 2020-01-31\n",
        "[[IgnoredVulns]]\nid = \"GHSA-a b\"\nignoreUntil = 2020-01-31\n",
        "[[IgnoredVulns]]\nignoreUntil = 2020-01-31\n[[IgnoredVulns]]\nid = \"GHSA-a\"\n",
        "[[IgnoredVulns]]\nid = \"GHSA-a\"\nignoreUntil = 2020-13-31\n",
    ] {
        let (ok, text) = run(&[("osv-scanner.toml", toml)], &[], &ONE);
        assert!(!ok, "{toml}: {text}");
        assert!(!text.contains("still applies"), "{toml}: {text}");
    }
}

/// The `osv-scanner.toml` the audit step leaves for the scanner when the
/// trusted commit holds `toml`, and the step's output.
fn suppressions_after_the_step(toml: &str) -> (String, String) {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("repo");
    std::fs::create_dir_all(&work).unwrap();
    let base = [("osv-scanner.toml", toml)];
    let trusted = exception_repo(&work, &levels("warn", "block"), &base, &[]);
    let out = run_audit_step(&work, &trusted, &ONE);
    let left = std::fs::read_to_string(work.join("osv-scanner.toml")).unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (left, text)
}

/// TOML allows the key in quotes, so the step reads it there too: the date
/// leaves the scanner's copy, the entry stays, and the warning is printed.
#[test]
fn the_step_reads_a_review_date_whose_key_is_in_quotes() {
    for date in [
        "\"ignoreUntil\" = 2020-01-31",
        "'ignoreUntil' = 2020-01-31",
        "  \"ignoreUntil\"=2020-01-31",
    ] {
        let toml = format!("[[IgnoredVulns]]\nid = \"GHSA-a\"\n{date}\nreason = \"r\"\n");
        let (left, text) = suppressions_after_the_step(&toml);
        assert!(
            text.contains("the review date 2020-01-31 of the exception for GHSA-a has passed"),
            "{date}: {text}"
        );
        let left: toml::Table = toml::from_str(&left).unwrap();
        let kept: toml::Table =
            toml::from_str("[[IgnoredVulns]]\nid = \"GHSA-a\"\nreason = \"r\"\n").unwrap();
        assert_eq!(left, kept, "{date}");
    }
}

/// The step reads the entries as TOML. A file no TOML reader accepts, and an
/// entry whose date is not a date there, reach the scanner byte for byte,
/// and no warning says that they still apply.
#[test]
fn the_step_leaves_an_unreadable_suppression_file_to_the_scanner() {
    for (what, toml, readable) in [
        (
            "two dates in one entry",
            "[[IgnoredVulns]]\nid = \"GHSA-a\"\nignoreUntil = 2999-01-31\nignoreUntil = 2020-01-31\n",
            false,
        ),
        (
            "an error elsewhere in the file",
            "[[IgnoredVulns]]\nid = \"GHSA-a\"\nignoreUntil = 2020-01-31\n\n[[IgnoredVulns]]\nid = GHSA-b\n",
            false,
        ),
        (
            "a date in quotes",
            "[[IgnoredVulns]]\nid = \"GHSA-a\"\nignoreUntil = \"2020-01-31\"\n",
            true,
        ),
        (
            "a time of day only",
            "[[IgnoredVulns]]\nid = \"GHSA-a\"\nignoreUntil = 10:00:00\n",
            true,
        ),
        (
            "an entry inside a text",
            "note = \"\"\"\n[[IgnoredVulns]]\nid = \"GHSA-a\"\nignoreUntil = 2020-01-31\n\"\"\"\n",
            true,
        ),
        (
            "an id and a date inside a reason",
            "[[IgnoredVulns]]\nid = \"GHSA-b\"\nreason = \"\"\"\nid = \"GHSA-a\"\nignoreUntil = 2020-01-31\n\"\"\"\n",
            true,
        ),
    ] {
        assert_eq!(toml::from_str::<toml::Table>(toml).is_ok(), readable, "{what}");
        let (left, text) = suppressions_after_the_step(toml);
        assert_eq!(left, toml, "{what}: {text}");
        assert!(!text.contains("still applies"), "{what}: {text}");
    }
}

/// Only the passed date of an entry leaves the scanner's copy. Read as TOML,
/// the rest is what the trusted commit holds: every other entry, a text of
/// several lines that looks like an entry, and a date that lies ahead.
#[test]
fn the_step_takes_out_only_the_passed_date_it_read() {
    let toml = "[[IgnoredVulns]]\nid = \"GHSA-b\"\nignoreUntil = 2999-01-31\nreason = \"\"\"\nid = \"GHSA-c\"\nignoreUntil = 2020-01-31\n\"\"\"\n\n[[IgnoredVulns]]\nreason = '''\n[[IgnoredVulns]]\nid = \"GHSA-d\"\n'''\nignoreUntil = 2020-01-31T10:00:00+02:00 # look again\nid = \"GHSA-a\"\n\n[[PackageOverrides]]\nname = \"demo\"\neffectiveUntil = 2020-01-31\n";
    let mut expected: toml::Table = toml::from_str(toml).unwrap();
    let entry = expected["IgnoredVulns"][1].as_table_mut().unwrap();
    assert!(entry.remove("ignoreUntil").unwrap().is_datetime());

    let (left, text) = suppressions_after_the_step(toml);
    let left: toml::Table = toml::from_str(&left).unwrap();
    assert_eq!(left, expected, "{text}");
    assert_eq!(text.matches("still applies").count(), 1, "{text}");
    assert!(
        text.contains("the review date 2020-01-31 of the exception for GHSA-a has passed"),
        "{text}"
    );
}

/// The hook example in the shipped CI guide accepts a finding by its id,
/// package and version together. A row whose review date has passed still
/// counts and draws the line that opens the task; a row without a date of
/// the calendar, two rows for one finding and an id with other characters
/// accept nothing.
#[test]
fn the_documented_hook_example_warns_on_a_passed_review_date() {
    let guide = include_str!("../../../assets/base/ci/README.md");
    let hook = guide
        .split_once("Example: accept the advisories")
        .and_then(|(_, rest)| rest.split_once("```sh\n"))
        .and_then(|(_, rest)| rest.split_once("```"))
        .map(|(hook, _)| hook)
        .expect("the hook example of the CI guide");
    let register = |date: &str| format!("GHSA-a\tdemo\t1.0.0\tteam\t{date}\taccepted\n");
    let step = |rows: &str, fake: &[(&str, &str)]| {
        run_exception_step(
            &[(HOOK, hook), ("docs/dependency-register.tsv", rows)],
            &[],
            fake,
        )
    };

    let (ok, text) = step(&register("2020-01-31"), &ONE);
    assert!(ok, "{text}");
    assert!(
        text.contains(
            "::warning::the review date 2020-01-31 of the exception for GHSA-a has passed"
        ) && text.contains("codeflow task new --standalone-reason"),
        "{text}"
    );
    let (ok, text) = step(&register("2999-01-31"), &ONE);
    assert!(ok, "{text}");
    assert!(!text.contains("review date"), "{text}");
    let (ok, text) = step(&register("2020-01-31"), &TWO);
    assert!(!ok, "{text}");
    assert!(text.contains("not accepted: GHSA-c\t"), "{text}");
    // The form of a date is not enough: it stands in the calendar.
    for date in [
        "",
        "soon",
        "2020-1-1",
        "2999-02-30",
        "2999-02-29",
        "2100-02-29",
        "2999-04-31",
        "2999-13-01",
        "2999-00-10",
        "2999-01-00",
    ] {
        let (ok, text) = step(&register(date), &ONE);
        assert!(!ok, "{date:?}: {text}");
        assert!(
            text.contains("row 1 of docs/dependency-register.tsv"),
            "{text}"
        );
    }
    let (ok, text) = step(&register("2996-02-29"), &ONE);
    assert!(ok, "a leap day: {text}");

    // The package and the version count, not the id alone.
    for row in [
        "GHSA-a\tother\t1.0.0\tteam\t2999-01-31\taccepted\n",
        "GHSA-a\tdemo\t2.0.0\tteam\t2999-01-31\taccepted\n",
        "GHSA-a\t\t\tteam\t2999-01-31\taccepted\n",
    ] {
        let (ok, text) = step(row, &ONE);
        assert!(!ok, "{row}: {text}");
        assert!(text.contains("not accepted: GHSA-a\tdemo\t1.0.0"), "{text}");
    }

    // Two rows for the same finding: neither counts, and both are named.
    let twice = format!(
        "GHSA-b\tdemo\t1.0.0\tteam\t2999-01-31\taccepted\n{}{}",
        register("2020-01-31"),
        register("2999-01-31")
    );
    let (ok, text) = step(&twice, &ONE);
    assert!(!ok, "{text}");
    assert!(
        text.contains("rows 2 and 3 of docs/dependency-register.tsv"),
        "{text}"
    );
    assert!(!text.contains("still applies"), "{text}");

    // An id with other characters never reaches a command line.
    for id in ["GHSA-a$(touch$IFS'x')", "GHSA-a\"", "GHSA-a`x`", "-a"] {
        let row = format!("{id}\tdemo\t1.0.0\tteam\t2020-01-31\taccepted\n");
        let (ok, text) = step(&row, &[("OSV_FAKE_IDS", &id.replace('"', "\\\""))]);
        assert!(!ok, "{id}: {text}");
        assert!(!text.contains("codeflow task new"), "{id}: {text}");
        assert!(
            text.contains("row 1 of docs/dependency-register.tsv"),
            "{id}: {text}"
        );
    }
}

/// At the warn level the hook still lists what it accepts, and findings it
/// does not accept are reported without failing the step.
#[test]
fn the_project_exception_hook_reports_at_the_warn_level() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("repo");
    std::fs::create_dir_all(&work).unwrap();
    let trusted = exception_repo(
        &work,
        &levels("warn", "warn"),
        &[(HOOK, ACCEPTING_HOOK), ("docs/register.txt", "GHSA-a\n")],
        &[],
    );
    let out = run_audit_step(&work, &trusted, &[("OSV_FAKE_IDS", "GHSA-a GHSA-c")]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{out:?}");
    assert!(
        text.contains("accepted by the project exception hook: GHSA-a\t"),
        "{text}"
    );
    assert!(text.contains("not accepted: GHSA-c\t"), "{text}");
    assert!(text.contains("::warning::dependency advisories"), "{text}");
}

/// The shipped gate runs the short tests (`essential`) on pull requests and
/// on pushes to the protected branch, and the full test on the nightly
/// schedule and manual runs. Without a config, and when no short target would
/// run, it runs full on every event.
#[test]
fn the_shipped_gate_runs_the_full_test_only_at_night_and_by_hand() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("repo");
    std::fs::create_dir_all(work.join(".codeflow")).unwrap();
    let root = work.canonicalize().unwrap();
    let line = |mode: &str| {
        format!(
            "codeflow test --strict --mode {mode} HOOK_VALUE=unset PWD={}",
            root.display()
        )
    };
    let config = work.join(".codeflow/test-config.json");
    let both = r#"{"targets":[{"name":"t","modes":{"essential":{"command":"true"},"full":{"command":"true"}}}]}"#;
    // The gate's answer: 0 a target would run, 3 none would.
    for (body, answer, event, mode) in [
        (None, "0", Some("pull_request"), "full"),
        (None, "0", Some("push"), "full"),
        (Some(both), "0", Some("pull_request"), "essential"),
        (Some(both), "0", Some("push"), "essential"),
        (Some(both), "3", Some("pull_request"), "full"),
        (Some(both), "3", Some("push"), "full"),
        (Some(both), "0", Some("schedule"), "full"),
        (Some(both), "0", Some("workflow_dispatch"), "full"),
        (Some(both), "0", Some("an_event_added_later"), "full"),
        (Some(both), "0", None, "full"),
    ] {
        match body {
            Some(body) => std::fs::write(&config, body).unwrap(),
            None => {
                let _ = std::fs::remove_file(&config);
            }
        }
        let (out, log) = run_test_step_on(&work, event, &[("WOULD_RUN", answer)]);
        assert!(out.status.success(), "{event:?}: {out:?}");
        assert_eq!(log.trim(), line(mode), "answer {answer} on {event:?}");
    }
    assert!(
        !job(CI, "gates").contains("\n    if:"),
        "the gates job runs on every event"
    );
}

/// The question which tests would run can end with an error, 2 being the one
/// of a codeflow that does not know the question. The step then fails with
/// the text of that error and runs no test; the full test is not a way around
/// it.
#[test]
fn an_error_in_the_question_fails_the_step_with_its_text() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("repo");
    std::fs::create_dir_all(work.join(".codeflow")).unwrap();
    std::fs::write(work.join(".codeflow/test-config.json"), "{}").unwrap();
    for event in ["pull_request", "push"] {
        for answer in ["1", "2", "101"] {
            let env = [("WOULD_RUN", answer), ("WOULD_SAY", "helper is skipped")];
            let (out, log) = run_test_step_on(&work, Some(event), &env);
            assert!(!out.status.success(), "{event}, {answer}: {out:?}");
            assert_eq!(log, "", "{event}, {answer}");
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(text.contains("helper is skipped"), "{text}");
            assert!(
                text.contains("::error::codeflow could not tell which short tests would run")
                    && text.contains("older than 4.3.0 does not know the question"),
                "{text}"
            );
        }
    }
}

/// The pull request that raises the pin from 4.2 runs the 4.2 codeflow its
/// target pins, which does not know the question. That codeflow runs the
/// full test without being asked. From 4.3.0 on, an error of the question
/// still fails the step.
#[test]
fn a_pinned_codeflow_older_than_4_3_runs_the_full_test_unasked() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("repo");
    std::fs::create_dir_all(work.join(".codeflow")).unwrap();
    std::fs::write(work.join(".codeflow/test-config.json"), "{}").unwrap();
    git(&work, &["init", "-q", "-b", "main"]);
    for (pinned, asked) in [
        ("4.2.3", false),
        ("3.9.0", false),
        ("4.3.0", true),
        ("5.0.1", true),
    ] {
        std::fs::write(
            work.join(".codeflow/project.toml"),
            format!("scaffold_version = \"{pinned}\"\n"),
        )
        .unwrap();
        git(&work, &["add", "-A"]);
        git(
            &work,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.test",
                "commit",
                "-q",
                "-m",
                pinned,
            ],
        );
        let head = git(&work, &["rev-parse", "HEAD"]);
        let env = [
            ("WOULD_RUN", "2"),
            ("WOULD_SAY", "unexpected argument '--would-run'"),
            ("PIN_REF", head.trim()),
        ];
        let (out, log) = run_test_step_on(&work, Some("pull_request"), &env);
        if asked {
            assert!(!out.status.success(), "{pinned}: {out:?}");
            assert_eq!(log, "", "{pinned}");
        } else {
            assert!(out.status.success(), "{pinned}: {out:?}");
            assert!(
                log.starts_with("codeflow test --strict --mode full "),
                "{pinned}: {log}"
            );
        }
    }
}

/// The question is asked after the project setup hook, in the environment
/// that the gate gets, so what the hook exports changes the answer.
#[test]
fn the_question_is_asked_after_the_setup_in_the_gate_environment() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("repo");
    std::fs::create_dir_all(work.join(".codeflow")).unwrap();
    std::fs::write(work.join(".codeflow/test-config.json"), "{}").unwrap();
    for (before, after, mode) in [("3", "0", "essential"), ("0", "3", "full")] {
        std::fs::write(
            work.join(".codeflow/ci-setup.sh"),
            format!("export WOULD_RUN={after} HOOK_VALUE=set\n"),
        )
        .unwrap();
        let (out, log) = run_test_step_on(&work, Some("push"), &[("WOULD_RUN", before)]);
        assert!(out.status.success(), "{out:?}");
        assert!(
            log.starts_with(&format!(
                "codeflow test --strict --mode {mode} HOOK_VALUE=set "
            )),
            "{before} before the hook, {after} after it: {log}"
        );
    }
}

/// The step with the real `codeflow`: a short target that is switched off, or
/// that does not run in CI, is no reason to choose the short tests, so the
/// full ones run. A config that leaves nothing to run, that cannot be read,
/// or whose short target needs one that CI skips, fails; no choice ends green
/// without a test.
#[test]
fn the_shipped_gate_chooses_the_short_tests_only_when_one_would_run() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("repo");
    std::fs::create_dir_all(work.join(".codeflow")).unwrap();
    git(&work, &["init", "-q", "-b", "main"]);
    let home = dir.path().join("home");
    let program = format!(
        "unset CODEFLOW_REQUIRE_GATE_GRANT CODEFLOW_GATE_GRANT_FILE CARGO_TARGET_DIR\n\
         export CI=true CODEFLOW_HOME='{}'\nexec '{}' \"$@\"\n",
        home.display(),
        env!("CARGO_BIN_EXE_codeflow")
    );
    let log = dir.path().join("calls.log");
    let target = |name: &str, extra: &str, modes: &[&str]| {
        let modes: Vec<String> = modes
            .iter()
            .map(|mode| {
                format!(
                    r#""{mode}":{{"command":"echo {name} {mode} >> '{}'"}}"#,
                    log.display()
                )
            })
            .collect();
        format!(
            r#"{{"name":"{name}","runner":"custom"{extra},"modes":{{{}}}}}"#,
            modes.join(",")
        )
    };
    let both = ["essential", "full"];
    let config = |targets: &[String]| {
        format!(
            r#"{{"schema_version":"1.0","targets":[{}]}}"#,
            targets.join(",")
        )
    };
    let nightly = target("long", "", &["full"]);
    let off = target("short", r#","enabled":false"#, &both);
    let not_in_ci = target("short", r#","ci_skip":true"#, &both);
    for (body, event, ran) in [
        (
            config(&[target("short", "", &both), nightly.clone()]),
            "push",
            Some("short essential"),
        ),
        (
            config(&[target("short", "", &["essential"]), nightly.clone()]),
            "schedule",
            Some("long full"),
        ),
        (
            config(&[off.clone(), nightly.clone()]),
            "push",
            Some("long full"),
        ),
        (
            config(&[off.clone(), nightly.clone()]),
            "pull_request",
            Some("long full"),
        ),
        (
            config(&[not_in_ci.clone(), nightly.clone()]),
            "push",
            Some("long full"),
        ),
        (
            config(&[
                target("short", r#","requires":["helper"]"#, &["essential"]),
                target("helper", r#","ci_skip":true"#, &["essential"]),
                nightly.clone(),
            ]),
            "push",
            None,
        ),
        // Both are skipped in CI, so neither asks for the other there.
        (
            config(&[
                target("lint", r#","ci_skip":true,"requires":["tools"]"#, &both),
                target("tools", r#","ci_skip":true"#, &both),
                nightly.clone(),
            ]),
            "push",
            Some("long full"),
        ),
        (config(&[nightly]), "push", Some("long full")),
        (config(&[off]), "push", None),
        (config(&[not_in_ci]), "push", None),
        ("{ not json".to_string(), "push", None),
    ] {
        std::fs::write(work.join(".codeflow/test-config.json"), &body).unwrap();
        let (out, log) = run_test_step_with(&work, Some(event), &[], &program);
        assert_eq!(out.status.success(), ran.is_some(), "{body}: {out:?}");
        assert_eq!(log.trim(), ran.unwrap_or_default(), "{body} on {event}");
    }
}

/// sathyassn/codeflow#48: the full-history secret scan runs on a schedule
/// and on demand; TSK-449 puts the full gate on the schedule too. The
/// schedule is one run every night: fixed minute and hour, every day.
#[test]
fn the_ci_workflow_schedules_the_full_scan_and_the_full_gate() {
    let on = CI
        .split("\non:\n")
        .nth(1)
        .and_then(|rest| rest.split("\n\n").next())
        .unwrap();
    for event in ["pull_request:", "push:", "schedule:", "workflow_dispatch:"] {
        assert!(on.contains(event), "{event}: {on}");
    }
    let crons: Vec<Vec<&str>> = on
        .lines()
        .filter_map(|line| line.trim().strip_prefix("- cron: "))
        .map(|cron| cron.trim_matches('"').split(' ').collect())
        .collect();
    assert_eq!(crons.len(), 1, "one schedule: {on}");
    let [minute, hour, day, month, weekday] = crons[0][..] else {
        panic!("a cron line has five fields: {on}");
    };
    assert!(minute.parse::<u8>().is_ok_and(|m| m < 60), "{on}");
    assert!(hour.parse::<u8>().is_ok_and(|h| h < 24), "{on}");
    assert_eq!([day, month, weekday], ["*"; 3], "every night: {on}");
    assert!(!job(CI, "gates").contains("\n    if:"));
    assert!(!job(CI, "secret-scan").contains("\n    if:"));
}

/// The job-level text of `id` in a workflow, up to the next job.
fn job<'w>(workflow: &'w str, id: &str) -> &'w str {
    let start = workflow
        .find(&format!("\n  {id}:\n"))
        .unwrap_or_else(|| panic!("job {id}"))
        + 1;
    let rest = &workflow[start..];
    let mut offset = rest.find('\n').unwrap() + 1;
    for line in rest[offset..].split_inclusive('\n') {
        if line.starts_with("  ") && !line.starts_with("   ") && line.trim_end().ends_with(':') {
            break;
        }
        offset += line.len();
    }
    &rest[..offset]
}

/// The expression that selects the pull request's base commit.
const BASE_SHA_REF: &str = "${{ github.event.pull_request.base.sha }}";

/// The checkout of the verdict job (TSK-336): the run's own commit, which
/// on `pull_request_target` is the default branch's tip whatever the pull
/// request targets.
const AUTHORITY_REF: &str = "${{ github.sha }}";

/// The `with:` block of the first checkout step in `job_text`.
fn checkout_block(job_text: &str) -> &str {
    job_text
        .split("- uses: actions/checkout@")
        .nth(1)
        .and_then(|rest| rest.split("\n\n").next())
        .expect("a checkout step")
}

/// The checkout step's `ref:` value, when it sets one.
fn checkout_ref(checkout: &str) -> Option<String> {
    checkout
        .lines()
        .find_map(|l| l.trim().strip_prefix("ref: "))
        .map(str::to_string)
}

/// What a workflow's checkout `ref:` resolves to for `event`: the commit a
/// run checks out, or `None` for GitHub's default checkout. Only the forms
/// the shipped workflows use are understood; anything else fails the test.
fn resolve_ref(
    expr: Option<&str>,
    event: &str,
    base_sha: &str,
    authority_sha: &str,
) -> Option<String> {
    match expr {
        None => None,
        Some(e) if e == BASE_SHA_REF => Some(base_sha.to_string()),
        Some(e) if e == AUTHORITY_REF => {
            assert_eq!(event, "pull_request_target", "the verdict job's only event");
            Some(authority_sha.to_string())
        }
        Some(other) => panic!("unrecognised checkout ref {other}"),
    }
}

/// TSK-1177: the one secret is the authority App's key, read only by the
/// authority job, never by the enforcing job.
#[test]
fn only_the_authority_job_holds_the_app_key() {
    assert_eq!(POLICY.matches("secrets.").count(), 1);
    assert!(
        job(POLICY, "authority").contains("APP_KEY: ${{ secrets.CODEFLOW_AUTHORITY_APP_KEY }}"),
        "the authority job holds the App key"
    );
    assert!(
        !job(POLICY, "commit-lint").contains("secrets."),
        "no secret reaches the enforcing job"
    );
}

#[test]
fn the_enforcing_job_runs_the_target_workflow_and_reads_the_head_as_data() {
    // pull_request_target alone, never pull_request: GitHub runs this file
    // from the default branch, never from the pull request. Push, schedule
    // and dispatch start the registry workflow instead, so no such run
    // creates a check under the verdict's name (TSK-336 R1-1).
    let on_block = |workflow: &'static str| {
        workflow
            .split("\non:\n")
            .nth(1)
            .and_then(|rest| rest.split("\n\n").next())
            .unwrap()
    };
    let on = on_block(POLICY);
    assert!(on.contains("pull_request_target:"), "{on}");
    for event in [
        "  pull_request:",
        "push:",
        "schedule:",
        "workflow_dispatch:",
    ] {
        assert!(!on.contains(event), "{on}");
    }
    let registry_on = on_block(REGISTRY);
    for event in ["push:", "schedule:", "workflow_dispatch:"] {
        assert!(registry_on.contains(event), "{registry_on}");
    }
    assert!(!registry_on.contains("pull_request"), "{registry_on}");
    // TSK-1040: one group per pull request queues every event (no run is
    // cancelled or replaced). The registry workflow has no group, so a
    // registry run is never replaced by a queued event.
    assert_eq!(POLICY.matches("concurrency:").count(), 1, "one group");
    assert!(
        POLICY.contains(
            "\nconcurrency:\n  group: ${{ format('{0}-pr-{1}', github.workflow, \
             github.event.pull_request.number) }}\n  \
             cancel-in-progress: false\n  queue: max\n\njobs:\n"
        ),
        "no event cancels or replaces a run"
    );
    assert!(
        !POLICY.contains("cancel-in-progress: ${{"),
        "cancellation is never an expression"
    );
    assert!(!REGISTRY.contains("concurrency:"));
    assert!(REGISTRY.contains("\npermissions:\n  contents: read\n"));
    assert!(!REGISTRY.contains("secrets.") && !REGISTRY.contains(": write"));
    assert!(POLICY.contains("\npermissions:\n  contents: read\n"));
    assert!(!POLICY.contains(": write"), "the token stays read-only");
    // The judging run reads the body when it runs, so the newest body is
    // judged even by a run that waited in the queue; the event's copy is unused.
    assert!(!POLICY.contains("github.event.pull_request.body"));
    // The body reaches `codeflow ci` as a file: the runner prints a step's
    // `env:` values and its arguments, so neither may carry the text.
    assert!(!POLICY.contains("CODEFLOW_PR_BODY"));
    assert!(!POLICY.contains("outputs.text"));
    assert!(POLICY.contains("BODY_FILE: ${{ runner.temp }}/pr-body.md"));
    assert!(POLICY.contains("--pr-body-file \"$BODY_FILE\""));
    assert!(POLICY.contains("/pulls/${PR_NUMBER}\" -o \"${RUNNER_TEMP}/pull.json\""));

    // TSK-336: the verdict job is the policy workflow's only job and has
    // no `if`, since a skipped job still reports its check; the registry
    // check has its own workflow and name. TSK-1368: it carries the name
    // the rulesets require.
    let enforcing = job(POLICY, "commit-lint");
    assert!(enforcing.contains("    name: \"commit standards\"\n"));
    assert!(!enforcing.contains("\n    if: "));
    assert!(!POLICY.contains("registry-check:"));
    let registry = job(REGISTRY, "registry-check");
    assert!(registry.contains("    name: registry check\n"));
    assert!(!registry.contains("\n    if: "));
    assert!(registry.contains("codeflow ids check"));
    assert!(!POLICY.contains("name: commit standards"));
    // Its one job is the registry check; no job name in it is a `trusted:`
    // verdict (its comments may say why).
    let parsed: serde_yaml::Value = serde_yaml::from_str(REGISTRY).unwrap();
    let names: Vec<&str> = parsed["jobs"]
        .as_mapping()
        .unwrap()
        .values()
        .map(|job| job["name"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(names, ["registry check"]);
    // The checkout is the run's own commit, the default branch's tip on
    // pull_request_target, never the base or the head.
    let checkout = checkout_block(enforcing);
    assert_eq!(
        checkout_ref(checkout).as_deref(),
        Some(AUTHORITY_REF),
        "{checkout}"
    );
    assert!(
        !checkout.contains("head") && !checkout.contains("repository:"),
        "{checkout}"
    );
    // The pin is read from the authority checkout, and the policy and the
    // work-record baseline are the authority's.
    assert!(enforcing.contains("PIN_REF: HEAD"));
    assert!(
        enforcing.contains("--policy-from \"$AUTHORITY_SHA\" --baseline-from \"$AUTHORITY_SHA\"")
    );
    // The base and the head are fetched as refs and only named by sha.
    assert!(enforcing.contains("refs/pull/${PR_NUMBER}/head:refs/codeflow/pr-head"));
    assert!(enforcing.contains("\"+${BASE_SHA}:refs/codeflow/pr-base\""));
    for forbidden in [
        "git checkout",
        "git switch",
        "./",
        "bash ",
        "sh ",
        "npm ",
        "cargo ",
    ] {
        let runs: Vec<String> = run_blocks(enforcing, "");
        assert!(
            runs.iter().all(|r| !r.contains(forbidden)),
            "the enforcing job never runs head content ({forbidden})"
        );
    }
    // No skipped twin: no other workflow defines the enforcing check name.
    assert!(!CI.contains("name: commit standards"));
    assert!(!CI.contains("  pull_request_target:"));
}

/// The step names of `job_text` in order, with `uses:` steps by action.
fn step_names(job_text: &str) -> Vec<String> {
    job_text
        .lines()
        .filter_map(|line| {
            let line = line.trim_start();
            line.strip_prefix("- name: ")
                .map(str::to_owned)
                .or_else(|| {
                    line.strip_prefix("- uses: ")
                        .map(|action| action.split('@').next().unwrap_or("").to_owned())
                })
        })
        .collect()
}

const ASSERT_STEP: &str = "Assert the authority checkout";

/// TSK-336 AC-1: the verdict job resolves the default branch first, and
/// after the checkout asserts after every step that the checkout is still
/// that commit with no tracked file changed. Each assertion is the same
/// script, and each refuses a moved or edited checkout.
#[test]
fn the_verdict_job_asserts_the_authority_after_every_step() {
    let enforcing = job(POLICY, "commit-lint");
    let names = step_names(enforcing);
    assert_eq!(names[0], "Resolve the authority", "{names:?}");
    assert_eq!(names[1], "actions/checkout", "{names:?}");
    for pair in names[1..].chunks(2) {
        assert_eq!(
            pair.get(1).map(String::as_str),
            Some(ASSERT_STEP),
            "{names:?}"
        );
    }
    let asserts = run_blocks(enforcing, ASSERT_STEP);
    assert_eq!(asserts.len(), names.len() / 2, "{names:?}");
    assert!(asserts.iter().all(|block| block == &asserts[0]));

    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    git(repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "a\n").unwrap();
    git(repo, &["add", "."]);
    git(
        repo,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@e",
            "commit",
            "-q",
            "-m",
            "a",
        ],
    );
    let authority = git(repo, &["rev-parse", "HEAD"]);
    let check = |sha: &str| {
        Command::new("bash")
            .args(["-c", &asserts[0]])
            .current_dir(repo)
            .env("AUTHORITY_SHA", sha)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .output()
            .unwrap()
    };
    assert!(check(&authority).status.success());
    // Another commit checked out, or a tracked file edited, fails closed.
    std::fs::write(repo.join("a.txt"), "b\n").unwrap();
    let edited = check(&authority);
    assert_eq!(edited.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&edited.stdout).contains("nothing is judged"));
    git(repo, &["checkout", "-q", "--", "a.txt"]);
    git(
        repo,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@e",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "b",
        ],
    );
    assert_eq!(check(&authority).status.code(), Some(1));
}

/// TSK-336 AC-1: the verdict job refuses a run that is not for the default
/// branch on `pull_request_target`, or whose commit is not a full id, before
/// anything is checked out.
#[test]
fn the_verdict_job_refuses_a_run_not_for_the_default_branch() {
    let script = run_blocks(job(POLICY, "commit-lint"), "Resolve the authority")
        .into_iter()
        .next()
        .expect("the resolve step");
    let sha = "0123456789abcdef0123456789abcdef01234567";
    let dir = tempfile::tempdir().unwrap();
    let summary = dir.path().join("summary");
    let resolve = |event: &str, default: &str, gh_ref: &str, sha: &str| {
        Command::new("bash")
            .args(["-c", &script])
            .env("EVENT", event)
            .env("DEFAULT_BRANCH", default)
            .env("GITHUB_REF", gh_ref)
            .env("AUTHORITY_SHA", sha)
            .env("GITHUB_STEP_SUMMARY", &summary)
            .output()
            .unwrap()
    };
    let ok = resolve("pull_request_target", "main", "refs/heads/main", sha);
    assert!(
        ok.status.success(),
        "{}",
        String::from_utf8_lossy(&ok.stdout)
    );
    assert!(String::from_utf8_lossy(&ok.stdout).contains(&format!("judged by main@{sha}")));
    for (event, default, gh_ref, commit) in [
        // The pull request's target, a line, as the run's ref.
        (
            "pull_request_target",
            "main",
            "refs/heads/integration/x",
            sha,
        ),
        // A lookalike nested branch.
        ("pull_request_target", "main", "refs/heads/main/x", sha),
        ("pull_request_target", "", "refs/heads/main", sha),
        ("pull_request", "main", "refs/heads/main", sha),
        ("workflow_dispatch", "main", "refs/heads/main", sha),
        ("pull_request_target", "main", "refs/heads/main", "main"),
    ] {
        let out = resolve(event, default, gh_ref, commit);
        assert_eq!(out.status.code(), Some(1), "{event} {gh_ref} {commit}");
        assert!(String::from_utf8_lossy(&out.stdout).contains("nothing is judged"));
    }
}

/// A pull request that edits the enforcing workflow to pass, raises the pin
/// and relaxes the policy changes nothing: the `pull_request_target` run
/// reads the workflow, the pin and the policy from the target.
#[test]
fn a_pr_editing_the_workflow_changes_neither_the_pin_nor_the_verdict() {
    judge_a_forged_head("9.9.9");
}

/// SPC-013 R-104 (TSK-110): a head that lowers the pin while it touches the
/// workflow and the policy is judged by the target's binary, as a raise is.
#[test]
fn a_pr_lowering_the_pin_is_still_judged_by_the_target_binary() {
    judge_a_forged_head("1.0.0");
}

/// A head that sets its own pin to `head_pin`, forges the workflow, relaxes
/// the policy and breaks both the commit format and the target's tightened
/// branch-naming rule; the target's pinned binary and policy judge it and
/// block.
fn judge_a_forged_head(head_pin: &str) {
    let dir = tempfile::tempdir().unwrap();
    let releases = dir.path().join("releases");
    publish(&releases, "1.2.3");
    publish(&releases, head_pin);
    let origin = dir.path().join("origin");
    let (base, head) = commit_forged_head(&origin, head_pin);

    // The pull_request_target run: the target checkout, the head as data.
    let target = dir.path().join("target");
    codeflow_fixture::clone(
        dir.path(),
        origin.to_str().unwrap(),
        target.to_str().unwrap(),
    )
    .env("GIT_CONFIG_GLOBAL", "/dev/null")
    .env("GIT_CONFIG_SYSTEM", "/dev/null")
    .run();
    git(
        &target,
        &["fetch", "-q", "origin", "forged/x:refs/codeflow/pr-head"],
    );
    assert_eq!(git(&target, &["rev-parse", "refs/codeflow/pr-head"]), head);

    let workflow =
        std::fs::read_to_string(target.join(".github/workflows/codeflow-policy.yml")).unwrap();
    assert_eq!(workflow, POLICY, "the run uses the target's workflow");
    let install = run_install(&install_script(&workflow), &target, "HEAD", &releases);
    assert!(install.out.status.success(), "{}", install.stderr());
    assert_eq!(
        install.installed_version().as_deref(),
        Some("codeflow 1.2.3")
    );

    assert_forged_head_blocked(&origin, &target, &dir.path().join("home"), &base, &head);
}

/// Set up `origin` with the enforcing workflow and tightened target policy on
/// `main`, plus branch `forged/x` with a forged workflow, `head_pin`, relaxed
/// policy and a non-conventional commit. Returns `(base, head)` with `main`
/// checked out.
fn commit_forged_head(origin: &Path, head_pin: &str) -> (String, String) {
    std::fs::create_dir_all(origin).unwrap();
    repo(origin, "1.2.3");
    std::fs::create_dir_all(origin.join(".github/workflows")).unwrap();
    std::fs::write(origin.join(".github/workflows/codeflow-policy.yml"), POLICY).unwrap();
    // Shipped policy blocks commit_format and warns on branch_naming; the
    // target raises branch_naming to block too, and each edit is asserted to
    // change the text, so no built-in default can hide a pass.
    let shipped = include_str!("../../../assets/base/policy.json");
    let target_policy = shipped.replace(
        "\"branch_naming\": \"warn\"",
        "\"branch_naming\": \"block\"",
    );
    assert_ne!(target_policy, shipped, "the target blocks branch_naming");
    assert!(
        target_policy.contains("\"commit_format\": \"block\""),
        "the target blocks commit_format"
    );
    std::fs::write(origin.join(".codeflow/policy.json"), &target_policy).unwrap();
    git(origin, &["add", "."]);
    git(origin, &["commit", "-m", "ci: add the enforcing workflow"]);

    // The head: an always-green workflow, its own pin, a relaxed policy, a
    // branch name that breaks the target's tightened rule, and a commit that
    // breaks the format rule.
    git(origin, &["checkout", "-b", "forged/x"]);
    // The forgery replaces the whole verdict block (the policy presence
    // check and the `codeflow ci` call) with a step that always passes.
    let start = POLICY
        .find("        run: |\n          if ! git cat-file -e \"${AUTHORITY_SHA}:.codeflow/policy.json\"")
        .expect("the verdict block");
    let call = "--policy-from \"$AUTHORITY_SHA\" --baseline-from \"$AUTHORITY_SHA\" \
                --pr-body-file \"$BODY_FILE\"\n";
    let end = start + POLICY[start..].find(call).expect("the verdict call") + call.len();
    assert!(POLICY[start..end].contains("\n          codeflow ci --base \"$BASE_SHA\""));
    let forged = [&POLICY[..start], "        run: exit 0\n", &POLICY[end..]].concat();
    assert_ne!(forged, POLICY);
    assert!(!forged.contains("codeflow ci --base"), "never judges");
    std::fs::write(origin.join(".github/workflows/codeflow-policy.yml"), forged).unwrap();
    std::fs::write(
        origin.join(".codeflow/project.toml"),
        project_toml(head_pin),
    )
    .unwrap();
    let relaxed = target_policy
        .replace("\"commit_format\": \"block\"", "\"commit_format\": \"off\"")
        .replace("\"branch_naming\": \"block\"", "\"branch_naming\": \"off\"");
    assert_ne!(relaxed, target_policy, "the head relaxes target rules");
    assert!(
        relaxed.contains("\"commit_format\": \"off\""),
        "the head turns commit_format off"
    );
    assert!(
        relaxed.contains("\"branch_naming\": \"off\""),
        "the head turns branch_naming off"
    );
    std::fs::write(origin.join(".codeflow/policy.json"), relaxed).unwrap();
    git(origin, &["add", "."]);
    git(origin, &["commit", "-m", "Make every check pass"]);
    let head = git(origin, &["rev-parse", "HEAD"]);
    git(origin, &["checkout", "main"]);
    let base = git(origin, &["rev-parse", "main"]);
    (base, head)
}

/// Run both the enforcing workflow verdict step on `target` and `codeflow ci`
/// from the forged head checkout on `origin`, asserting that both block on the
/// target's commit-format and branch-naming rules.
fn assert_forged_head_blocked(origin: &Path, target: &Path, home: &Path, base: &str, head: &str) {
    // The verdict step as the default branch's workflow writes it, with
    // the default branch as the authority.
    let enforced = run_verdict_step(target, home, base, base, head, "forged/x");
    assert_forged_blocks(&enforced);

    // Run from the head's own tree, the relaxed policy no longer judges
    // the range: the policy is read at the base as git data
    // (sathyassn/codeflow#22), so the checkout cannot choose it.
    git(origin, &["checkout", "-q", "forged/x"]);
    let forged_run = Command::new(env!("CARGO_BIN_EXE_codeflow"))
        .args([
            "ci", "--base", base, "--head", head, "--branch", "forged/x", "--actor", "unknown",
        ])
        .current_dir(origin)
        .env("CODEFLOW_HOME", home)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env_remove("CODEFLOW_PR_BODY")
        .env_remove("GITHUB_EVENT_NAME")
        .env_remove("GIT_DIR")
        .output()
        .unwrap();
    assert_forged_blocks(&forged_run);
}

fn assert_forged_blocks(out: &Output) {
    let text = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(
        text.contains("policy rule git.commit_format (block)"),
        "{text}"
    );
    assert!(
        text.contains("policy rule git.branch_naming (block)"),
        "{text}"
    );
}

/// A repository whose default branch `main` pins 1.2.3 and allows a
/// 50-character description, an `integration/check` target pinning 1.2.4
/// that refuses more than 10 characters, and `feat/longer` on it with a
/// 24-character description. Returns the target's commit and the head's; `main` is left
/// checked out.
fn default_and_integration_targets(origin: &Path) -> (String, String) {
    std::fs::create_dir_all(origin).unwrap();
    repo(origin, "1.2.3");
    let policy = include_str!("../../../assets/base/policy.json");
    assert!(policy.contains("\"commit_desc_max_len\": 50,"));
    std::fs::write(origin.join(".codeflow/policy.json"), policy).unwrap();
    git(origin, &["add", "."]);
    git(origin, &["commit", "-m", "chore: add the policy"]);

    git(origin, &["checkout", "-q", "-b", "integration/check"]);
    let line_policy = policy.replace(
        "\"commit_desc_max_len\": 50,",
        "\"commit_desc_max_len\": 10,\n    \"commit_length\": \"block\",",
    );
    assert_ne!(
        line_policy, policy,
        "the integration line tightens commit_desc_max_len"
    );
    assert!(
        line_policy.contains("\"commit_format\": \"block\","),
        "the shipped policy blocks commit_format so commit_length can block"
    );
    assert!(line_policy.contains("\"commit_desc_max_len\": 10,"));
    std::fs::write(origin.join(".codeflow/policy.json"), line_policy).unwrap();
    std::fs::write(origin.join(".codeflow/project.toml"), project_toml("1.2.4")).unwrap();
    git(origin, &["add", "."]);
    git(origin, &["commit", "-m", "chore: tighten"]);
    let base = git(origin, &["rev-parse", "HEAD"]);

    git(origin, &["checkout", "-q", "-b", "feat/longer"]);
    std::fs::write(origin.join("change.txt"), "fixture\n").unwrap();
    git(origin, &["add", "."]);
    git(origin, &["commit", "-m", "feat: add a longer description"]);
    let head = git(origin, &["rev-parse", "HEAD"]);
    git(origin, &["checkout", "-q", "main"]);
    (base, head)
}

/// The verdict step of the enforcing job exactly as the workflow writes
/// it, run from `checkout` with the event's values.
fn run_verdict_step(
    checkout: &Path,
    home: &Path,
    authority: &str,
    base: &str,
    head: &str,
    branch: &str,
) -> Output {
    let step = run_blocks(job(POLICY, "commit-lint"), "codeflow ci (")
        .into_iter()
        .next()
        .expect("the verdict step");
    let bin = Path::new(env!("CARGO_BIN_EXE_codeflow")).parent().unwrap();
    // TSK-1040: the step reads the body from the file the body step wrote.
    std::fs::create_dir_all(home).unwrap();
    let body_file = home.join("pr-body.md");
    std::fs::write(
        &body_file,
        "## Summary\n\nA fixture change.\n\n- One file.\n\n## Changes\n\n- The fixture file.\n\n\
         ## Reviews\n\nNone for this fixture.\n\nTask: fixture-unit\n",
    )
    .unwrap();
    Command::new("bash")
        .args(["-c", &step])
        .current_dir(checkout)
        .env(
            "PATH",
            format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()),
        )
        .env("AUTHORITY_SHA", authority)
        .env("BASE_SHA", base)
        .env("HEAD_SHA", head)
        .env("HEAD_REF", branch)
        .env("BODY_FILE", &body_file)
        .env("ACTOR", "unknown")
        .env("CODEFLOW_HOME", home)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env_remove("CODEFLOW_PR_BODY")
        .env_remove("GITHUB_ACTIONS")
        .env_remove("GITHUB_EVENT_NAME")
        .env_remove("GITHUB_EVENT_PATH")
        .env_remove("GIT_DIR")
        .output()
        .unwrap()
}

/// TSK-336 AC-1: a pull request into a line is judged by the default
/// branch, never by the line. GitHub runs the enforcing workflow from the
/// default branch with `GITHUB_SHA` at its tip; the job checks out exactly
/// that commit and passes it as the policy and baseline authority, so the
/// line's stricter policy and its own pin judge nothing. The default branch
/// allows a 50-character description and pins 1.2.3; the line allows 10
/// and pins 1.2.4. Before TSK-336 the job checked out the line and failed
/// the head's 24-character description; the default branch's verdict
/// passes it.
#[test]
fn a_pull_request_into_a_line_is_judged_by_the_default_branch() {
    let dir = tempfile::tempdir().unwrap();
    let releases = dir.path().join("releases");
    publish(&releases, "1.2.3");
    publish(&releases, "1.2.4");
    let origin = dir.path().join("origin");
    let (base, head) = default_and_integration_targets(&origin);
    let authority = git(&origin, &["rev-parse", "main"]);

    // The checkout the workflow names for every pull request is the run's
    // own commit, the default branch's tip, whatever the target.
    let policy_ref = checkout_ref(checkout_block(job(POLICY, "commit-lint")));
    for target in [&base, &authority] {
        assert_eq!(
            resolve_ref(
                policy_ref.as_deref(),
                "pull_request_target",
                target,
                &authority
            )
            .as_deref(),
            Some(authority.as_str()),
            "the line's commit never selects the checkout"
        );
    }

    let target = dir.path().join("target");
    codeflow_fixture::clone(
        dir.path(),
        origin.to_str().unwrap(),
        target.to_str().unwrap(),
    )
    .env("GIT_CONFIG_GLOBAL", "/dev/null")
    .env("GIT_CONFIG_SYSTEM", "/dev/null")
    .run();
    git(&target, &["checkout", "-q", "--detach", &authority]);
    git(
        &target,
        &["fetch", "-q", "origin", "feat/longer:refs/codeflow/pr-head"],
    );
    let install = run_install(&install_script(POLICY), &target, "HEAD", &releases);
    assert!(install.out.status.success(), "{}", install.stderr());
    assert_eq!(
        install.installed_version().as_deref(),
        Some("codeflow 1.2.3"),
        "the default branch's pin, never the line's"
    );

    let home = dir.path().join("home");
    let judged = run_verdict_step(&target, &home, &authority, &base, &head, "feat/longer");
    let text = String::from_utf8_lossy(&judged.stderr);
    let said = String::from_utf8_lossy(&judged.stdout);
    assert_eq!(judged.status.code(), Some(0), "{said}{text}");
    assert!(!text.contains("over the 10-char limit"), "{text}");
    assert!(
        said.contains(&format!(
            "verifying against .codeflow/policy.json at {}",
            &authority[..8]
        )),
        "{said}"
    );

    // The same step given the line as its authority shows what the line's
    // policy would have refused.
    let by_line = run_verdict_step(&target, &home, &base, &base, &head, "feat/longer");
    let line_text = String::from_utf8_lossy(&by_line.stderr);
    assert_eq!(by_line.status.code(), Some(1), "{line_text}");
    assert!(line_text.contains("over the 10-char limit"), "{line_text}");
}

/// TSK-336 AC-1 (review round 1, R1-2): a default branch with no
/// `.codeflow/policy.json` has no policy to judge with, so the verdict step
/// refuses before `codeflow ci` runs, never falling back to the shipped
/// defaults the CLI selects for a local adoption range (TSK-1077).
#[test]
fn the_verdict_refuses_a_default_branch_without_a_policy() {
    let dir = tempfile::tempdir().unwrap();
    let origin = dir.path().join("origin");
    let (base, head) = default_and_integration_targets(&origin);
    let target = dir.path().join("target");
    codeflow_fixture::clone(
        dir.path(),
        origin.to_str().unwrap(),
        target.to_str().unwrap(),
    )
    .env("GIT_CONFIG_GLOBAL", "/dev/null")
    .env("GIT_CONFIG_SYSTEM", "/dev/null")
    .run();
    let main = git(&origin, &["rev-parse", "main"]);
    git(&target, &["checkout", "-q", "--detach", &main]);
    git(
        &target,
        &["fetch", "-q", "origin", "feat/longer:refs/codeflow/pr-head"],
    );
    git(&target, &["rm", "-q", ".codeflow/policy.json"]);
    git(
        &target,
        &[
            "-c",
            "user.name=fixture",
            "-c",
            "user.email=fixture@example.com",
            "commit",
            "-qm",
            "chore: drop the policy",
        ],
    );
    let authority = git(&target, &["rev-parse", "HEAD"]);

    let home = dir.path().join("home");
    let judged = run_verdict_step(&target, &home, &authority, &base, &head, "feat/longer");
    let said = String::from_utf8_lossy(&judged.stdout);
    let text = String::from_utf8_lossy(&judged.stderr);
    assert_eq!(judged.status.code(), Some(1), "{said}{text}");
    assert!(
        said.contains(&format!(
            "::error::the default branch at {authority} has no .codeflow/policy.json, so nothing is judged"
        )),
        "{said}"
    );
    assert!(!said.contains("shipped defaults"), "{said}");

    // The same step with the policy present runs codeflow ci.
    let present = run_verdict_step(&target, &home, &main, &base, &head, "feat/longer");
    let present_said = String::from_utf8_lossy(&present.stdout);
    assert!(
        present_said.contains("verifying against .codeflow/policy.json at"),
        "{present_said}"
    );
}

/// Runs one step's script from the shipped policy workflow against a local
/// pull request API (`file://`), as the runner would, and returns the
/// outcome with the step output file.
fn run_policy_step(
    step_prefix: &str,
    pull_json: Option<&str>,
    env: &[(&str, &str)],
) -> (Output, String) {
    run_step_of(POLICY, step_prefix, pull_json, env)
}

/// `run_policy_step` for a step of `workflow`, which may be one job's text.
fn run_step_of(
    workflow: &str,
    step_prefix: &str,
    pull_json: Option<&str>,
    env: &[(&str, &str)],
) -> (Output, String) {
    // Values here are fixed test strings with no quote in them.
    let exports: Vec<String> = env
        .iter()
        .map(|(key, value)| format!("export {key}='{value}'\n"))
        .collect();
    let mut script = exports.join("");
    script.push_str(
        &run_blocks(workflow, step_prefix)
            .into_iter()
            .next()
            .unwrap_or_else(|| panic!("step {step_prefix}")),
    );
    let dir = tempfile::tempdir().unwrap();
    let api = dir.path().join("api/repos/o/r/pulls");
    std::fs::create_dir_all(&api).unwrap();
    if let Some(json) = pull_json {
        std::fs::write(api.join("7"), json).unwrap();
    }
    let temp = dir.path().join("tmp");
    std::fs::create_dir_all(&temp).unwrap();
    let output_file = dir.path().join("github-output");
    std::fs::write(&output_file, "").unwrap();
    let mut command = Command::new("bash");
    command
        .args(["-c", &script])
        .env(
            "GITHUB_API_URL",
            format!("file://{}", dir.path().join("api").display()),
        )
        .env("GITHUB_REPOSITORY", "o/r")
        .env("GITHUB_OUTPUT", &output_file)
        .env("RUNNER_TEMP", &temp)
        .env("GH_TOKEN", "unused")
        .env("PR_NUMBER", "7");
    let out = command.output().expect("bash runs");
    (out, std::fs::read_to_string(&output_file).unwrap())
}

fn pull(head: &str, base: &str, body: &str) -> String {
    serde_json::json!({"head": {"sha": head}, "base": {"ref": base}, "body": body}).to_string()
}

/// The digest the body step logs for `body`: sha256 of the text and a newline.
fn body_digest(body: &str) -> String {
    let out = Command::new("sh")
        .args([
            "-c",
            "printf '%s\\n' \"$1\" | shasum -a 256 | cut -d ' ' -f 1",
        ])
        .arg("sh")
        .arg(body)
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

const JUDGED_HEAD: &str = "1111111111111111111111111111111111111111";

fn run_recheck(after: Option<&str>, digest: &str) -> Output {
    run_policy_step(
        "the pull request is unchanged",
        after,
        &[
            ("JUDGED_HEAD", JUDGED_HEAD),
            ("JUDGED_BASE", "main"),
            ("JUDGED_DIGEST", digest),
        ],
    )
    .0
}

#[test]
fn the_body_is_logged_as_a_digest_never_as_text() {
    let body = "## Summary\nSECRET-BODY-TEXT mentions $(whoami) and `id`\n";
    let (out, written) = run_policy_step(
        "Read the pull request's current body",
        Some(&pull(JUDGED_HEAD, "main", body)),
        &[],
    );
    let log = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "{log}");
    let digest = body_digest(body);
    assert_eq!(digest.len(), 64, "{digest}");
    assert!(written.contains(&format!("digest={digest}\n")), "{written}");
    assert!(
        log.contains(&format!("sha256 {digest}")),
        "the digest is logged: {log}"
    );
    assert!(
        !log.contains("SECRET-BODY-TEXT"),
        "the text is never logged: {log}"
    );
    assert!(
        !written.contains("SECRET-BODY-TEXT"),
        "no step output carries the text: {written}"
    );
}

/// Runs the body-reading step and then the `codeflow ci` step the way the
/// runner does, with a stand-in `codeflow` that records where it found the
/// body. Returns the combined log and what the stand-in saw.
fn run_body_then_ci(body: &str) -> (String, String) {
    let dir = tempfile::tempdir().unwrap();
    let api = dir.path().join("api/repos/o/r/pulls");
    std::fs::create_dir_all(&api).unwrap();
    std::fs::write(api.join("7"), pull(JUDGED_HEAD, "main", body)).unwrap();
    let temp = dir.path().join("tmp");
    let bin = dir.path().join("bin");
    std::fs::create_dir_all(&temp).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    let marker = dir.path().join("marker");
    let fake = bin.join("codeflow");
    std::fs::write(
        &fake,
        "#!/bin/sh\necho \"codeflow $*\"\nfile=\nwhile [ $# -gt 0 ]; do\n  \
         [ \"$1\" = --pr-body-file ] && file=$2\n  shift\ndone\n\
         grep -q CANARY-BODY-TEXT \"$file\" && echo file-has-body >> \"$MARKER\"\n\
         env | grep -q CANARY-BODY-TEXT && echo env-has-body >> \"$MARKER\"\nexit 0\n",
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let output_file = dir.path().join("github-output");
    std::fs::write(&output_file, "").unwrap();
    // TSK-336: the step refuses an authority with no policy before it runs
    // codeflow, so the stand-in runs from a checkout that carries one.
    let checkout = dir.path().join("checkout");
    std::fs::create_dir_all(checkout.join(".codeflow")).unwrap();
    git(&checkout, &["init", "-q", "-b", "main"]);
    std::fs::write(checkout.join(".codeflow/policy.json"), "{}\n").unwrap();
    git(&checkout, &["add", "."]);
    git(
        &checkout,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@e",
            "commit",
            "-q",
            "-m",
            "policy",
        ],
    );
    let authority = git(&checkout, &["rev-parse", "HEAD"]);
    let step = |prefix: &str| {
        run_blocks(POLICY, prefix)
            .into_iter()
            .next()
            .unwrap_or_else(|| panic!("step {prefix}"))
    };
    let script = format!(
        "export PATH='{}':\"$PATH\"\nexport MARKER='{}'\n{}\n\
         export AUTHORITY_SHA='{authority}' BASE_SHA=b HEAD_SHA=h HEAD_REF=r ACTOR=a BODY_FILE='{}/pr-body.md'\n{}",
        bin.display(),
        marker.display(),
        step("Read the pull request's current body"),
        temp.display(),
        step("codeflow ci (commit"),
    );
    let out = Command::new("bash")
        .args(["-c", &script])
        .current_dir(&checkout)
        .env(
            "GITHUB_API_URL",
            format!("file://{}", dir.path().join("api").display()),
        )
        .env("GITHUB_REPOSITORY", "o/r")
        .env("GITHUB_OUTPUT", &output_file)
        .env("RUNNER_TEMP", &temp)
        .env("GH_TOKEN", "unused")
        .env("PR_NUMBER", "7")
        .output()
        .expect("bash runs");
    let log = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "{log}");
    (log, std::fs::read_to_string(&marker).unwrap_or_default())
}

#[test]
fn the_body_text_never_reaches_the_log_or_the_codeflow_environment() {
    let body = "## Summary\nCANARY-BODY-TEXT $(id) `id`\n";
    let (log, seen) = run_body_then_ci(body);
    assert!(
        !log.contains("CANARY-BODY-TEXT"),
        "neither the steps nor the arguments of codeflow ci carry the text: {log}"
    );
    assert!(log.contains("--pr-body-file"), "{log}");
    assert!(
        log.contains(&format!("sha256 {}", body_digest(body))),
        "{log}"
    );
    assert_eq!(
        seen, "file-has-body\n",
        "codeflow ci reads the body from the file and not from its environment"
    );
}

#[test]
fn the_last_step_passes_when_head_base_and_body_are_unchanged() {
    let body = "same body\n";
    let after = pull(JUDGED_HEAD, "main", body.trim_end());
    let out = run_recheck(Some(&after), &body_digest(body.trim_end()));
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn the_last_step_fails_with_its_own_message_for_each_change() {
    let digest = body_digest("judged body");
    for (after, message) in [
        (
            pull(
                "2222222222222222222222222222222222222222",
                "main",
                "judged body",
            ),
            "head changed while this run judged it",
        ),
        (
            pull(JUDGED_HEAD, "release", "judged body"),
            "base branch changed while this run judged it",
        ),
        (
            pull(JUDGED_HEAD, "main", "edited body"),
            "body changed while this run judged it",
        ),
    ] {
        let out = run_recheck(Some(&after), &digest);
        let text = String::from_utf8_lossy(&out.stdout).to_string()
            + &String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{text}");
        assert!(text.contains(message), "{message}: {text}");
        assert!(
            !text.contains("judged body"),
            "the body is never printed: {text}"
        );
    }
}

#[test]
fn the_last_step_fails_closed_when_the_read_fails_or_is_unreadable() {
    let digest = body_digest("judged body");
    // The API has no such pull request: the read fails.
    let out = run_recheck(None, &digest);
    let text =
        String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(
        text.contains("cannot read the pull request again"),
        "{text}"
    );
    // The answer is not a pull request (no head): unreadable fails too.
    for bad in [
        "{}",
        "not json",
        r#"{"head":{"sha":null},"base":{"ref":"main"}}"#,
    ] {
        let out = run_recheck(Some(bad), &digest);
        let text = String::from_utf8_lossy(&out.stdout).to_string()
            + &String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{bad}: {text}");
        assert!(text.contains("fails closed"), "{bad}: {text}");
    }
    // A run with no recorded digest cannot show the body is unchanged.
    let after = pull(JUDGED_HEAD, "main", "judged body");
    let out = run_recheck(Some(&after), "");
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stdout).contains("recorded no body digest"));
}

/// The release impact job's steps in order, parsed from this repository's
/// workflow, with each step's label.
fn release_impact_steps() -> Vec<(String, serde_yaml::Value)> {
    let parsed: serde_yaml::Value = serde_yaml::from_str(OWN_POLICY).unwrap();
    parsed["jobs"]["release-impact"]["steps"]
        .as_sequence()
        .unwrap()
        .iter()
        .map(|step| {
            let label = step["name"]
                .as_str()
                .or_else(|| step["uses"].as_str())
                .unwrap_or_default();
            (label.to_owned(), step.clone())
        })
        .collect()
}

/// The release impact job reads its body as commit standards does: into a
/// file, logged only as a digest, and handed to `scripts/release.py` with
/// `--body-file`. The runner prints a step's `env:` values, so a body in
/// `env:` would reach the log. The body step and the script step run as the
/// workflow writes them, with a stand-in `python3`.
#[test]
fn the_release_impact_job_hands_the_body_to_its_script_as_a_file() {
    let steps = release_impact_steps();
    let validate = &steps
        .iter()
        .find(|(label, _)| label == "Validate reviewed release intent")
        .expect("the release verdict step")
        .1;
    let declared = serde_yaml::to_string(&validate["env"]).unwrap();
    assert!(!declared.contains("steps.body"), "{declared}");
    assert_eq!(
        validate["env"]["BODY_FILE"].as_str(),
        Some("${{ runner.temp }}/pr-body.md"),
        "{declared}"
    );

    let dir = tempfile::tempdir().unwrap();
    let body = "## Release impact\nCANARY-BODY-TEXT $(id) `id`\n";
    let api = dir.path().join("api/repos/o/r/pulls");
    std::fs::create_dir_all(&api).unwrap();
    std::fs::write(api.join("7"), pull(JUDGED_HEAD, "main", body)).unwrap();
    let temp = dir.path().join("tmp");
    let bin = dir.path().join("bin");
    std::fs::create_dir_all(&temp).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    let marker = dir.path().join("marker");
    let fake = bin.join("python3");
    std::fs::write(
        &fake,
        "#!/bin/sh\necho \"python3 $*\"\nfile=\nwhile [ $# -gt 0 ]; do\n  \
         [ \"$1\" = --body-file ] && file=$2\n  shift\ndone\n\
         [ -n \"$file\" ] && grep -q CANARY-BODY-TEXT \"$file\" && echo file-has-body >> \"$MARKER\"\n\
         env | grep -q CANARY-BODY-TEXT && echo env-has-body >> \"$MARKER\"\nexit 0\n",
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let output_file = dir.path().join("github-output");
    std::fs::write(&output_file, "").unwrap();
    let job_text = job(OWN_POLICY, "release-impact");
    let step = |prefix: &str| {
        run_blocks(job_text, prefix)
            .into_iter()
            .next()
            .unwrap_or_else(|| panic!("step {prefix}"))
    };
    let script = format!(
        "export PATH='{}':\"$PATH\"\nexport MARKER='{}'\n{}\n\
         export BASE_SHA=b HEAD_SHA=h BASE_REF=main BODY_FILE='{}/pr-body.md'\n{}",
        bin.display(),
        marker.display(),
        step("Read the pull request's current body"),
        temp.display(),
        step("Validate reviewed release intent"),
    );
    let out = Command::new("bash")
        .args(["-c", &script])
        .env(
            "GITHUB_API_URL",
            format!("file://{}", dir.path().join("api").display()),
        )
        .env("GITHUB_REPOSITORY", "o/r")
        .env("GITHUB_OUTPUT", &output_file)
        .env("RUNNER_TEMP", &temp)
        .env("GH_TOKEN", "unused")
        .env("PR_NUMBER", "7")
        .output()
        .expect("bash runs");
    let log = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "{log}");
    assert!(!log.contains("CANARY-BODY-TEXT"), "{log}");
    assert!(log.contains("--body-file"), "{log}");
    assert!(
        log.contains(&format!("sha256 {}", body_digest(body))),
        "{log}"
    );
    let written = std::fs::read_to_string(&output_file).unwrap();
    assert!(!written.contains("CANARY-BODY-TEXT"), "{written}");
    assert_eq!(
        std::fs::read_to_string(&marker).unwrap_or_default(),
        "file-has-body\n",
        "the script reads the body from the file and not from its environment"
    );
}

/// The release impact job ends with the recheck commit standards ends with,
/// after its verdict, so a queued run cannot pass on a body, head or base
/// branch that changed while it judged them. The step runs as the workflow
/// writes it, on the digest the job's own body step records.
#[test]
fn the_release_impact_job_fails_a_run_whose_pull_request_changed() {
    const RECHECK: &str = "the pull request is unchanged";
    let job_text = job(OWN_POLICY, "release-impact");
    let block = |text: &str| {
        run_blocks(text, RECHECK)
            .into_iter()
            .next()
            .expect("the recheck step")
    };
    assert_eq!(block(job_text), block(job(OWN_POLICY, "commit-lint")));
    assert_eq!(block(job_text), block(job(POLICY, "commit-lint")));

    let steps = release_impact_steps();
    let at = |prefix: &str| {
        steps
            .iter()
            .position(|(label, _)| label.starts_with(prefix))
    };
    let recheck = at(RECHECK).expect("the recheck step");
    assert!(at("Validate reviewed release intent").unwrap() < recheck);
    assert_eq!(recheck, steps.len() - 2, "only an assertion follows it");
    assert_eq!(steps[recheck + 1].0, ASSERT_STEP);
    let env = &steps[recheck].1["env"];
    assert_eq!(
        env["JUDGED_DIGEST"].as_str(),
        Some("${{ steps.body.outputs.digest }}")
    );
    assert_eq!(
        env["JUDGED_HEAD"].as_str(),
        Some("${{ github.event.pull_request.head.sha }}")
    );
    assert_eq!(
        env["JUDGED_BASE"].as_str(),
        Some("${{ github.event.pull_request.base.ref }}")
    );

    // The digest this job's body step records, then the recheck against it.
    let judged = "judged body";
    let (read, written) = run_step_of(
        job_text,
        "Read the pull request's current body",
        Some(&pull(JUDGED_HEAD, "main", judged)),
        &[],
    );
    assert!(
        read.status.success(),
        "{}",
        String::from_utf8_lossy(&read.stderr)
    );
    let digest = written
        .lines()
        .find_map(|line| line.strip_prefix("digest="))
        .expect("the body step records a digest")
        .to_owned();
    let run = |after: Option<&str>| {
        run_step_of(
            job_text,
            RECHECK,
            after,
            &[
                ("JUDGED_HEAD", JUDGED_HEAD),
                ("JUDGED_BASE", "main"),
                ("JUDGED_DIGEST", digest.as_str()),
            ],
        )
        .0
    };
    let same = run(Some(&pull(JUDGED_HEAD, "main", judged)));
    assert!(
        same.status.success(),
        "{}",
        String::from_utf8_lossy(&same.stderr)
    );
    let edited = run(Some(&pull(JUDGED_HEAD, "main", "edited body")));
    let said = String::from_utf8_lossy(&edited.stdout);
    assert_eq!(edited.status.code(), Some(1), "{said}");
    assert!(
        said.contains("body changed while this run judged it"),
        "{said}"
    );
    assert!(!said.contains("edited body"), "{said}");
    let unread = run(None);
    assert_eq!(unread.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&unread.stdout).contains("cannot read the pull request again"));
}

#[test]
fn the_policy_workflow_documents_the_queue_limits() {
    let readme = include_str!("../../../assets/base/ci/README.md");
    for needed in [
        "100 runs",
        "queue: max",
        "after the last read",
        "actionlint",
    ] {
        assert!(readme.contains(needed), "README is missing: {needed}");
        if needed != "after the last read" {
            assert!(
                POLICY.contains(needed) || needed == "100 runs" && POLICY.contains("at most 100"),
                "workflow comment is missing: {needed}"
            );
        }
    }
    // The header comment wraps lines, so read it as one run of words.
    let header = POLICY.replace("\n# ", " ");
    assert!(
        header.contains("after that last read"),
        "the window is stated in the workflow"
    );
}
