//! Read a complete local gate result for a specific landed tree.

use std::collections::BTreeSet;
use std::io::{self, Read};
use std::path::Path;

use git2::{Oid, Repository};
use serde::Deserialize;

use super::gate::TEST_CONFIG_PATH;
use super::runner::deadline::TargetStatus;

/// A complete local gate run for the requested tree and configuration.
#[derive(Debug)]
pub struct LocalGateProof {
    passed_targets: BTreeSet<String>,
}

impl LocalGateProof {
    /// Whether this run actually executed and passed the named target.
    #[must_use]
    pub fn passed_target(&self, name: &str) -> bool {
        self.passed_targets.contains(name)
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
    state: TargetStatus,
    exit_code: i32,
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
) -> Result<LocalGateProof, String> {
    let root = repo.workdir().ok_or("the repository has no worktree")?;
    let landed_tree = repo
        .find_commit(landing)
        .and_then(|commit| commit.tree())
        .map_err(|error| format!("cannot read landing {landing}: {error}"))?;
    let config = landed_tree
        .get_path(Path::new(TEST_CONFIG_PATH))
        .map_err(|error| format!("cannot read landed {TEST_CONFIG_PATH}: {error}"))?;
    if !matches!(config.filemode(), 0o100_644 | 0o100_755) {
        return Err(format!("landed {TEST_CONFIG_PATH} is not a regular file"));
    }
    let config = repo
        .find_blob(config.id())
        .map_err(|error| error.to_string())?;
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
    let run: Run = serde_json::from_slice(&evidence)
        .map_err(|error| format!("cannot decode gate {run_id}: {error}"))?;
    let tested = Oid::from_str(&run.revision)
        .and_then(|oid| repo.find_commit(oid))
        .map_err(|error| format!("cannot resolve the gate's tested commit: {error}"))?;
    if tested.id().to_string() != run.revision || tested.tree_id() != landed_tree.id() {
        return Err("the tested commit has a different tree from the landing".into());
    }
    run.prove(
        run_id,
        landed_tree.id(),
        &super::delivery::digest(config.content()),
    )
}

impl Run {
    fn prove(
        self,
        run_id: uuid::Uuid,
        tree: Oid,
        config_digest: &str,
    ) -> Result<LocalGateProof, String> {
        if self.schema_version != 2 || self.run_id != run_id.to_string() {
            return Err("gate result has the wrong schema or run id".into());
        }
        if self.git_tree != tree.to_string() || self.config_digest != config_digest {
            return Err("gate result has the wrong tree or test configuration".into());
        }
        if !(self.mode == "full"
            && self.passed
            && self.complete
            && self.clean
            && self.generation_unchanged)
        {
            return Err("gate result is not a clean, complete full pass".into());
        }
        let mut passed_targets = BTreeSet::new();
        for target in self.outcomes {
            if target.state != TargetStatus::Passed
                || target.exit_code != 0
                || target.name.trim().is_empty()
                || !passed_targets.insert(target.name)
            {
                return Err("gate result contains an invalid or non-passing target outcome".into());
            }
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
        Ok(LocalGateProof { passed_targets })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
        let prove = |value| {
            serde_json::from_value::<Run>(value)
                .unwrap()
                .prove(id, tree, "config")
        };
        let proof = prove(run.clone()).unwrap();
        assert!(proof.passed_target("journey"));
        assert!(!proof.passed_target("unrun"));
        for (key, value) in [
            ("schema_version", json!(1)),
            ("run_id", json!(uuid::Uuid::new_v4().to_string())),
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
}
