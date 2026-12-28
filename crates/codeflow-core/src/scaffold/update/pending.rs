//! Shipped content retained until a person finishes a conflict proposal.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::scaffold::state::{
    guard_beneath_root, read_beneath_root, read_bytes_beneath_root, write_record, Baseline,
    InstalledManifest,
};
use crate::scaffold::{hash, ScaffoldError, Shown};
use crate::shown;

#[derive(Serialize, Deserialize)]
pub(super) struct PendingResolution {
    old_sha256: String,
    pub new_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shipped: Option<String>,
    /// True for checksum-only (`merge = false` or `binary = true`) entries:
    /// no baseline copy is kept and no conflict markers are written.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_baseline: bool,
}

pub(super) const PENDING_DIR: &str = ".codeflow/.pending-update";

pub(super) fn path(dest: &str) -> String {
    format!("{PENDING_DIR}/{dest}.json")
}

fn invalid(dest: &str, detail: &Shown) -> ScaffoldError {
    ScaffoldError::invalid(
        shown!("update resolution for {}", Shown::path(dest)),
        shown!("{}; update changed nothing", detail),
    )
}

impl PendingResolution {
    /// Refuse before any update writes. Both old and new hashes are allowed
    /// independently, so an interrupted baseline/manifest write can resume.
    pub fn read(
        root: &Path,
        dest: &str,
        installed: &InstalledManifest,
    ) -> Result<Option<Self>, ScaffoldError> {
        let text = read_beneath_root(root, &path(dest))?;
        // Preserve update's existing skip for an unsafe live destination when
        // it has no pending resolution. Pending paths always fail closed.
        if text.is_none()
            && matches!(
                guard_beneath_root(root, Path::new(dest)),
                Err(ScaffoldError::UnsafeSymlink { .. })
            )
        {
            return Ok(None);
        }
        if read_bytes_beneath_root(root, &format!("{dest}.new"))?.is_some() {
            return Err(invalid(
                dest,
                &shown!(
                    "resolve {}.new and move it over {}, then retry",
                    Shown::path(dest),
                    Shown::path(dest)
                ),
            ));
        }
        let Some(text) = text else {
            return Ok(None);
        };
        let pending: Self = serde_json::from_str(&text).map_err(|error| {
            invalid(
                dest,
                &shown!(
                    "cannot read {}: {}; restore the pending record",
                    Shown::path(path(dest)),
                    Shown::place(&crate::scaffold::ParsePlace::json(&error))
                ),
            )
        })?;
        let recorded = installed.files.get(dest).map(|file| file.sha256.as_str());
        let known = |value: Option<&str>| {
            value.is_some_and(|value| value == pending.old_sha256 || value == pending.new_sha256)
        };
        if pending.no_baseline {
            if pending.shipped.is_some() || !known(recorded) {
                return Err(invalid(
                    dest,
                    &Shown::fixed("manifest or pending record does not match the recorded shipped versions; restore the metadata from a known-good copy and retry"),
                ));
            }
            if read_bytes_beneath_root(root, dest)?.is_none() {
                return Err(invalid(
                    dest,
                    &Shown::fixed("resolved file is missing; restore it and retry"),
                ));
            }
            return Ok(Some(pending));
        }
        let baseline = Baseline::read(root, dest)?;
        let base_hash = baseline
            .as_ref()
            .map(|text| hash::sha256_hex(text.as_bytes()));
        let Some(shipped) = pending.shipped.as_deref() else {
            return Err(invalid(
                dest,
                &Shown::fixed("baseline, manifest or pending content does not match the recorded shipped versions; restore the metadata from a known-good copy and retry"),
            ));
        };
        if hash::sha256_hex(shipped.as_bytes()) != pending.new_sha256
            || !known(recorded)
            || !known(base_hash.as_deref())
        {
            return Err(invalid(
                dest,
                &Shown::fixed("baseline, manifest or pending content does not match the recorded shipped versions; restore the metadata from a known-good copy and retry"),
            ));
        }
        let current = read_bytes_beneath_root(root, dest)?;
        let Some(current) = current else {
            return Err(invalid(
                dest,
                &Shown::fixed("resolved file is missing; restore it and retry"),
            ));
        };
        // diffy's proposal always uses seven-character markers. Check each
        // marker independently, including a leftover separator. The lines
        // are read as bytes: a byte that is not UTF-8 elsewhere in the file
        // never hides a marker that is left.
        let marked = current.split(|byte| *byte == b'\n').any(|line| {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            [b"<<<<<<<", b"|||||||", b"=======", b">>>>>>>"]
                .iter()
                .any(|marker| {
                    line.strip_prefix(marker.as_slice())
                        .is_some_and(|rest| rest.is_empty() || rest.starts_with(b" "))
                })
        });
        if marked {
            return Err(invalid(
                dest,
                &Shown::fixed("resolve the remaining conflict markers and retry"),
            ));
        }
        Ok(Some(pending))
    }

    pub fn write(root: &Path, dest: &str, base: &str, shipped: &str) -> Result<(), ScaffoldError> {
        write_record(root, &path(dest), &Self::bytes(base, shipped)?)
    }

    pub fn write_no_baseline(
        root: &Path,
        dest: &str,
        old_sha256: &str,
        shipped: &[u8],
    ) -> Result<(), ScaffoldError> {
        write_record(
            root,
            &path(dest),
            &Self::no_baseline_bytes(old_sha256, shipped)?,
        )
    }

    /// The record [`Self::write`] stores for a 3-way-merged text file.
    pub fn bytes(base: &str, shipped: &str) -> Result<Vec<u8>, ScaffoldError> {
        let pending = Self {
            old_sha256: hash::sha256_hex(base.as_bytes()),
            new_sha256: hash::sha256_hex(shipped.as_bytes()),
            shipped: Some(shipped.to_string()),
            no_baseline: false,
        };
        Ok(serde_json::to_vec_pretty(&pending)?)
    }

    /// The checksum-only record [`Self::write_no_baseline`] stores for a
    /// `merge = false` or `binary = true` file (no second copy of file bytes).
    pub fn no_baseline_bytes(old_sha256: &str, shipped: &[u8]) -> Result<Vec<u8>, ScaffoldError> {
        let pending = Self {
            old_sha256: old_sha256.to_string(),
            new_sha256: hash::sha256_hex(shipped),
            shipped: None,
            no_baseline: true,
        };
        Ok(serde_json::to_vec_pretty(&pending)?)
    }
}
