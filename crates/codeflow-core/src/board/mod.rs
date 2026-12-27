//! Work boards: the `board/v1` export of a repository's goal and work, with
//! every state calculated from Git, test runs and review records
//! (ADR-NNNN, `docs/architecture/work-boards.md`).
//!
//! - `model`: the goal record and the shared result types (goal-record
//!   session).
//! - `goal`: reads and checks `project-management/goal.md` (goal-record
//!   session).
//! - `merge`: finds each task's merge on `main`.
//! - `state`: calculates states from facts; pure.
//! - `export`: reads the sources and builds the document.
//! - `online`: adds the host's facts.
//! - `people`: the `[people]` setting of the repository.
//! - `doc`: the `board/v1` types, canonical form and digest.

pub mod check;
pub mod doc;
pub mod export;
pub mod goal;
pub mod merge;
pub mod model;
pub mod online;
pub mod people;
pub mod state;

/// Sort key for record ids: the prefix, then the number as a number, so
/// `TSK-99` sorts before `TSK-100`. An id without a number sorts by text
/// after numbered ids of the same prefix.
#[must_use]
pub fn id_order(id: &str) -> (&str, u64, &str) {
    match id.split_once('-') {
        Some((prefix, rest)) => match rest.parse::<u64>() {
            Ok(number) => (prefix, number, ""),
            Err(_) => (prefix, u64::MAX, rest),
        },
        None => (id, u64::MAX, ""),
    }
}

/// The most bytes the board reads from one task or epic record, the goal
/// record or a count file: 4 MiB.
pub const FILE_LIMIT: u64 = 4 * 1024 * 1024;

/// The file at `path`, read with [`crate::nofollow::read_at_most`] under
/// [`FILE_LIMIT`].
///
/// # Errors
/// When the file cannot be opened or read, or is larger than the limit.
pub fn read_limited(path: &std::path::Path) -> std::io::Result<Vec<u8>> {
    crate::nofollow::read_at_most(&mut std::fs::File::open(path)?, FILE_LIMIT)
}

/// The bytes of the Git blob `oid`, under [`FILE_LIMIT`]. The size comes
/// from the object header, so a larger blob is refused before it is read,
/// with the same words [`read_limited`] gives for a file.
///
/// # Errors
/// When the object cannot be read, is not a blob, or is larger than the
/// limit.
pub fn read_blob_limited(repo: &git2::Repository, oid: git2::Oid) -> Result<Vec<u8>, String> {
    let (size, kind) = repo
        .odb()
        .and_then(|odb| odb.read_header(oid))
        .map_err(|failure| failure.message().to_string())?;
    if kind != git2::ObjectType::Blob {
        return Err(format!("{oid} is not a file"));
    }
    if u64::try_from(size).map_or(true, |size| size > FILE_LIMIT) {
        return Err(format!("the file is larger than {FILE_LIMIT} bytes"));
    }
    repo.find_blob(oid)
        .map(|blob| blob.content().to_vec())
        .map_err(|failure| failure.message().to_string())
}

/// Lower-case hex of `bytes`.
#[must_use]
pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut out, byte| {
            let _ = write!(out, "{byte:02x}");
            out
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_sort_by_number() {
        let mut ids = vec!["TSK-1741", "TSK-99", "TSK-100", "EPC-064"];
        ids.sort_by(|a, b| id_order(a).cmp(&id_order(b)));
        assert_eq!(ids, vec!["EPC-064", "TSK-99", "TSK-100", "TSK-1741"]);
    }
}
