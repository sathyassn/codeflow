//! Verify gate evidence for a specific landed tree.

use std::collections::BTreeSet;
use std::io::{self, Read};
use std::path::Path;

use git2::{Oid, Repository};
use serde::Deserialize;

use super::config::{self, TargetConfig};
use super::gate::TEST_CONFIG_PATH;
use super::runner::deadline::TargetStatus;

/// Gate results for the requested tree and configuration.
#[derive(Debug)]
pub struct GateProof {
    tree: Oid,
}

impl GateProof {
    /// Whether the whole gate passed on this tree.
    #[must_use]
    pub fn covers(&self, tree: Oid) -> bool {
        self.tree == tree
    }
}

#[derive(Deserialize)]
struct Run {
    schema_version: u32,
    run_id: String,
    revision: String,
    git_tree: String,
    config_digest: String,
    mode: String,
    passed: bool,
    complete: bool,
    clean: bool,
    generation_unchanged: bool,
    outcomes: Vec<TargetOutcome>,
    target_evidence: Vec<TargetExecution>,
}

#[derive(Deserialize)]
struct TargetOutcome {
    name: String,
    state: String,
    exit_code: Option<i32>,
}

#[derive(Deserialize)]
struct TargetExecution {
    name: String,
    mode: String,
    git_tree: String,
}

/// Read the run which the local gate copied to the repository's durable
/// evidence directory. The caller must supply the trusted CodeFlow home
/// from its authority context. A path selected by the work under review
/// cannot confer trust.
///
/// # Errors
/// The run, tested commit or landed configuration was unavailable or did
/// not prove a clean, complete pass of the landed tree.
pub fn read_local_gate(
    repo: &Repository,
    trusted_home: &Path,
    landing: Oid,
    run_id: uuid::Uuid,
) -> Result<GateProof, String> {
    let root = repo.workdir().ok_or("the repository has no worktree")?;
    let (landed_tree, config_digest, targets) = landed_inputs(repo, landing)?;
    let home = trusted_home
        .canonicalize()
        .map_err(|error| format!("cannot resolve the evidence folder: {error}"))?;
    let root_path = root.canonicalize().map_err(|error| error.to_string())?;
    let common_dir = repo
        .commondir()
        .canonicalize()
        .map_err(|error| error.to_string())?;
    if home.starts_with(root_path) || home.starts_with(common_dir) {
        return Err("durable gate evidence must be outside the tested repository".into());
    }
    let (parent, leaf) = crate::contained::split_leaf(trusted_home)
        .map_err(|error| format!("cannot locate the evidence folder: {error}"))?;
    let record = format!(
        "{leaf}/{}/{run_id}/run.json",
        super::delivery::durable_relative(root)
    );
    let evidence = crate::contained::Tree::open(parent)
        .and_then(|tree| tree.open_regular(&record))
        .and_then(|file| {
            crate::contained::single_name(&file)?;
            let mut bytes = Vec::new();
            let maximum = super::gate::EVIDENCE_FILE_LIMIT;
            if file.take(maximum + 1).read_to_end(&mut bytes)? as u64 > maximum {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "oversized gate result"));
            }
            Ok(bytes)
        })
        .map_err(|error| format!("cannot read durable gate {run_id}: {error}"))?;
    let run: Run = crate::strict_json::parse_strict_json(&evidence)
        .map_err(|error| format!("cannot decode gate {run_id}: {error}"))?;
    check_revision(repo, &run, landed_tree)?;
    if run.run_id != run_id.to_string() {
        return Err("gate result belongs to another local run".into());
    }
    run.prove(landed_tree, &config_digest, &targets, false)
}

fn landed_inputs(repo: &Repository, landing: Oid) -> Result<(Oid, String, Vec<TargetConfig>), String> {
    let tree = repo
        .find_commit(landing)
        .and_then(|commit| commit.tree())
        .map_err(|error| format!("cannot read landing {landing}: {error}"))?;
    let config = tree
        .get_path(Path::new(TEST_CONFIG_PATH))
        .map_err(|error| format!("cannot read landed {TEST_CONFIG_PATH}: {error}"))?;
    if !matches!(config.filemode(), 0o100_644 | 0o100_755) {
        return Err(format!("landed {TEST_CONFIG_PATH} is not a regular file"));
    }
    let config = repo
        .find_blob(config.id())
        .map_err(|error| error.to_string())?;
    let raw = std::str::from_utf8(config.content()).map_err(|error| error.to_string())?;
    let parsed = config::parse_test_config(Path::new(TEST_CONFIG_PATH), raw)
        .map_err(|error| error.to_string())?;
    Ok((
        tree.id(),
        super::delivery::digest(config.content()),
        parsed.targets,
    ))
}

fn check_revision(repo: &Repository, run: &Run, tree: Oid) -> Result<(), String> {
    let tested = Oid::from_str(&run.revision)
        .and_then(|oid| repo.find_commit(oid))
        .map_err(|error| format!("cannot resolve the gate's tested commit: {error}"))?;
    if tested.id().to_string() != run.revision || tested.tree_id() != tree {
        return Err("the tested commit has a different tree from the landing".into());
    }
    Ok(())
}

/// Identity of the producer approved for this repository's hosted gate.
#[derive(Debug, PartialEq, Eq)]
pub struct HostedProducer {
    pub repository_id: u64,
    pub workflow_id: u64,
    pub app_id: u64,
    /// Workflow contents at the revision that actually ran.
    pub workflow_blob: Oid,
}

/// Facts obtained from the forge about a single hosted gate job and artifact.
/// The consumer must obtain them from the forge under its trusted repository
/// identity. A requester-supplied object does not establish these facts.
#[derive(Debug)]
pub struct HostedGateAttempt<'a> {
    pub producer: HostedProducer,
    pub run_id: u64,
    pub latest_attempt: u32,
    pub job_attempt: u32,
    pub job_name: &'a str,
    pub job_conclusion: &'a str,
    pub tested_revision: Oid,
    pub artifact_run_id: u64,
    pub artifact_name: &'a str,
    pub artifact: &'a [u8],
}

/// Verify the current successful attempt of the repository's hosted gate.
/// The expected producer must come from the trusted target's authority.
///
/// # Errors
/// The attempt, artifact, tested tree or configuration does not match, or
/// the run has no passing targets.
pub fn verify_hosted_gate(
    repo: &Repository,
    landing: Oid,
    expected: &HostedProducer,
    observed: &HostedGateAttempt<'_>,
) -> Result<GateProof, String> {
    observed.verify_source(expected)?;
    let (tree, config, targets) = landed_inputs(repo, landing)?;
    let run: Run = crate::strict_json::parse_strict_json(observed.artifact)
        .map_err(|error| format!("cannot decode hosted gate artifact: {error}"))?;
    if run.revision != observed.tested_revision.to_string() {
        return Err("hosted gate artifact names a different tested revision".into());
    }
    check_revision(repo, &run, tree)?;
    run.prove(tree, &config, &targets, true)
}

impl HostedGateAttempt<'_> {
    fn verify_source(&self, expected: &HostedProducer) -> Result<(), String> {
        if &self.producer != expected || self.job_name != "codeflow gates" {
            return Err("hosted test result came from a different producer".into());
        }
        if self.run_id == 0
            || self.latest_attempt == 0
            || self.job_attempt != self.latest_attempt
            || self.job_conclusion != "success"
            || self.artifact_run_id != self.run_id
            || self.artifact_name != format!("codeflow-gate-gates-attempt-{}", self.latest_attempt)
        {
            return Err("hosted test result is not from the current successful gate attempt".into());
        }
        Ok(())
    }
}

impl Run {
    fn prove(
        self,
        tree: Oid,
        config_digest: &str,
        targets: &[TargetConfig],
        hosted: bool,
    ) -> Result<GateProof, String> {
        if self.schema_version != 2 || uuid::Uuid::parse_str(&self.run_id).is_err() {
            return Err("gate result has an unsupported schema or invalid run id".into());
        }
        if self.git_tree != tree.to_string() || self.config_digest != config_digest {
            return Err("gate result has the wrong tree or test configuration".into());
        }
        let expected_mode = if hosted {
            matches!(self.mode.as_str(), "essential" | "full")
        } else {
            self.mode == "full" && self.complete
        };
        if !(expected_mode && self.passed && self.clean && self.generation_unchanged) {
            return Err("gate result is not a clean pass of the required mode".into());
        }
        let eligible = targets
            .iter()
            .filter(|target| target.enabled && target.modes.contains_key(&self.mode));
        let (mut expected_skips, mut expected_passes) = (BTreeSet::new(), BTreeSet::new());
        for target in eligible {
            if hosted && target.ci_skip == Some(true) {
                expected_skips.insert(target.name.as_str());
            } else {
                expected_passes.insert(target.name.as_str());
            }
        }
        let mut passed_targets = BTreeSet::new();
        for target in self.outcomes {
            if expected_passes.remove(target.name.as_str())
                && target.state == TargetStatus::Passed.label()
                && target.exit_code == Some(0)
            {
                passed_targets.insert(target.name);
            } else if !(expected_skips.remove(target.name.as_str())
                && target.state == "skipped_in_ci"
                && target.exit_code.is_none())
            {
                return Err(format!("unexpected gate outcome for {}", target.name));
            }
        }
        if !expected_passes.is_empty() || !expected_skips.is_empty() {
            return Err("gate result omits configured targets".into());
        }
        if passed_targets.is_empty() {
            return Err("gate result contains no passing targets".into());
        }
        let mut executed = BTreeSet::new();
        for target in self.target_evidence {
            if target.git_tree != self.git_tree
                || target.mode != self.mode
                || !executed.insert(target.name)
            {
                return Err("a target's execution evidence does not match the run".into());
            }
        }
        if executed != passed_targets {
            return Err("passing targets do not match the execution evidence".into());
        }
        Ok(GateProof { tree })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_hosted_artifact_needs_the_approved_producer_and_current_green_attempt() {
        let producer = || HostedProducer {
            repository_id: 1,
            workflow_id: 2,
            app_id: 3,
            workflow_blob: Oid::zero(),
        };
        let mut observed = HostedGateAttempt {
            producer: producer(),
            run_id: 4,
            latest_attempt: 2,
            job_attempt: 2,
            job_name: "codeflow gates",
            job_conclusion: "success",
            tested_revision: Oid::zero(),
            artifact_run_id: 4,
            artifact_name: "codeflow-gate-gates-attempt-2",
            artifact: &[],
        };
        let expected = producer();
        assert!(observed.verify_source(&expected).is_ok());
        for status in ["failure", "skipped", "cancelled", "pending", ""] {
            observed.job_conclusion = status;
            assert!(observed.verify_source(&expected).is_err(), "{status}");
        }
        observed.job_conclusion = "success";
        observed.job_attempt = 1;
        assert!(observed.verify_source(&expected).is_err());
        observed.job_attempt = 2;
        observed.artifact_run_id = 5;
        assert!(observed.verify_source(&expected).is_err());
        observed.artifact_run_id = 4;
        observed.artifact_name = "codeflow-gate-gates-attempt-1";
        assert!(observed.verify_source(&expected).is_err());
        observed.artifact_name = "codeflow-gate-gates-attempt-2";
        observed.producer.app_id = 5;
        assert!(observed.verify_source(&expected).is_err());
    }

    #[test]
    fn only_the_complete_run_for_the_landed_tree_and_config_counts() {
        let id = uuid::Uuid::new_v4();
        let tree = Oid::zero();
        let run = json!({
            "schema_version": 2, "run_id": id.to_string(), "revision": tree.to_string(),
            "git_tree": tree.to_string(), "config_digest": "config", "mode": "full",
            "passed": true, "complete": true, "clean": true, "generation_unchanged": true,
            "outcomes": [{"name": "journey", "state": "passed", "exit_code": 0}],
            "target_evidence": [{"name": "journey", "mode": "full", "git_tree": tree.to_string()}]
        });
        let targets = config::parse_test_config(
            Path::new(TEST_CONFIG_PATH),
            r#"{"schema_version":"1","targets":[{"name":"journey","modes":{"full":{"command":"true"}}}]}"#,
        )
        .unwrap()
        .targets;
        let prove = |value| {
            serde_json::from_value::<Run>(value)
                .unwrap()
                .prove(tree, "config", &targets, false)
        };
        let proof = prove(run.clone()).unwrap();
        assert!(proof.covers(tree));
        for (key, value) in [
            ("schema_version", json!(1)),
            ("run_id", json!("not a run id")),
            ("git_tree", json!("other tree")),
            ("config_digest", json!("other config")),
            ("mode", json!("quick")),
            ("passed", json!(false)),
            ("complete", json!(false)),
            ("clean", json!(false)),
            ("generation_unchanged", json!(false)),
            ("outcomes", json!([])),
            ("outcomes", json!([{"name": "journey", "state": "failed", "exit_code": 1}])),
            ("outcomes", json!([{"name": "journey", "state": "passed", "exit_code": 1}])),
            ("target_evidence", json!([])),
            (
                "target_evidence",
                json!([{"name": "journey", "mode": "full", "git_tree": "different tree"}]),
            ),
        ] {
            let mut bad = run.clone();
            bad[key] = value;
            assert!(prove(bad).is_err(), "{key}");
        }
    }

    #[test]
    fn the_hosted_gate_must_run_every_target_required_in_its_mode() {
        let tree = Oid::zero();
        let mut targets = config::parse_test_config(
            Path::new(TEST_CONFIG_PATH),
            r#"{"schema_version":"1","targets":[
                {"name":"journey","modes":{"essential":{"command":"true"}}},
                {"name":"local","modes":{"essential":{"command":"true"}}}
            ]}"#,
        )
        .unwrap()
        .targets;
        let mut run = json!({
            "schema_version": 2, "run_id": uuid::Uuid::new_v4().to_string(),
            "revision": tree.to_string(), "git_tree": tree.to_string(),
            "config_digest": "config", "mode": "essential", "passed": true,
            "complete": false, "clean": true, "generation_unchanged": true,
            "outcomes": [{"name": "journey", "state": "passed", "exit_code": 0}],
            "target_evidence": [{"name": "journey", "mode": "essential", "git_tree": tree.to_string()}]
        });
        let prove = |value, targets: &[TargetConfig]| {
            serde_json::from_value::<Run>(value)
                .unwrap()
                .prove(tree, "config", targets, true)
        };
        assert!(prove(run.clone(), &targets).is_err());
        run["outcomes"]
            .as_array_mut()
            .unwrap()
            .push(json!({"name": "local", "state": "skipped_in_ci"}));
        assert!(prove(run.clone(), &targets).is_err());
        targets[1].ci_skip = Some(true);
        assert!(prove(run, &targets).is_ok());
    }
}
