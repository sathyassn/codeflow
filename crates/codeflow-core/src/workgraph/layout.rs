//! Canonical and compatibility paths for project-management records.
//!
//! `CodeFlow` writes the flat layout. The nested epic layout is retained as
//! read-only compatibility for existing repositories; all readers use these
//! enumerators so status, validation, recall, and allocation do not drift.

use std::fs;
use std::path::{Path, PathBuf};

use super::is_valid_task_format_id;

/// Bounded inventory for hostile-input readers; existing store/lint callers keep
/// their historical behavior. Paths follow exactly the layouts enumerated below.
#[derive(Default)]
pub(crate) struct RecordFiles {
    pub tasks: Vec<PathBuf>,
    pub epics: Vec<PathBuf>,
    pub specs: Vec<PathBuf>,
}

#[derive(Debug)]
pub(crate) enum InventoryError {
    LimitExceeded,
    Unreadable,
}

pub(crate) fn bounded_record_files(
    pm_root: &Path,
    maximum_entries: usize,
) -> Result<RecordFiles, InventoryError> {
    let mut remaining = maximum_entries;
    let mut files = RecordFiles::default();
    bounded_markdown_files(&pm_root.join("tasks"), &mut remaining, &mut files.tasks)?;
    bounded_markdown_files(&pm_root.join("specs"), &mut remaining, &mut files.specs)?;
    bounded_entries(
        &pm_root.join("epics"),
        &mut remaining,
        |entry, remaining| {
            let kind = entry.file_type().map_err(|_| InventoryError::Unreadable)?;
            let path = entry.path();
            if kind.is_file() && path.extension().is_some_and(|extension| extension == "md") {
                files.epics.push(path);
            } else if kind.is_dir() {
                let mut name = entry.file_name();
                name.push(".md");
                let nested = path.join(name);
                match fs::symlink_metadata(&nested) {
                    Ok(metadata) => {
                        charge_entry(remaining)?;
                        if metadata.file_type().is_file() {
                            files.epics.push(nested);
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(_) => return Err(InventoryError::Unreadable),
                }
                bounded_markdown_files(&path.join("tasks"), remaining, &mut files.tasks)?;
            }
            Ok(())
        },
    )?;
    files
        .tasks
        .sort_by(|a, b| crate::ids::compare_id_paths(a, b));
    files
        .epics
        .sort_by(|a, b| crate::ids::compare_id_paths(a, b));
    files
        .specs
        .sort_by(|a, b| crate::ids::compare_id_paths(a, b));
    Ok(files)
}

/// Look only in the flat and historical nested task homes when deciding whether
/// an uninitialized or lower-tier repository already carries `CodeFlow` work.
/// Unlike a complete inventory, this never enters the spec directory or reads
/// epic record contents; the bounded epics-directory walk only locates legacy
/// nested task homes. Task contents are deliberately not parsed here: malformed
/// TSK-shaped records must reach the normal workgraph validator.
pub(crate) fn has_task_record_path(
    pm_root: &Path,
    maximum_entries: usize,
) -> Result<bool, InventoryError> {
    // The parent must also be a real directory: checking only child paths
    // would follow a symlinked project-management directory outside the repo.
    if checked_directory_entries(pm_root)?.is_none() {
        return Ok(false);
    }
    let mut remaining = maximum_entries;
    if task_dir_has_record(&pm_root.join("tasks"), &mut remaining)? {
        return Ok(true);
    }

    let epics = pm_root.join("epics");
    let Some(entries) = checked_directory_entries(&epics)? else {
        return Ok(false);
    };
    for entry in entries {
        charge_entry(&mut remaining)?;
        let entry = entry.map_err(|_| InventoryError::Unreadable)?;
        if entry
            .file_type()
            .map_err(|_| InventoryError::Unreadable)?
            .is_dir()
            && task_dir_has_record(&entry.path().join("tasks"), &mut remaining)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn task_dir_has_record(dir: &Path, remaining: &mut usize) -> Result<bool, InventoryError> {
    let Some(entries) = checked_directory_entries(dir)? else {
        return Ok(false);
    };
    for entry in entries {
        charge_entry(remaining)?;
        let entry = entry.map_err(|_| InventoryError::Unreadable)?;
        if !entry
            .file_type()
            .map_err(|_| InventoryError::Unreadable)?
            .is_file()
        {
            continue;
        }
        let path = entry.path();
        if path.extension().is_some_and(|extension| extension == "md")
            && path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .is_some_and(is_valid_task_format_id)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn checked_directory_entries(dir: &Path) -> Result<Option<fs::ReadDir>, InventoryError> {
    match fs::symlink_metadata(dir) {
        Ok(metadata) if !metadata.file_type().is_dir() => return Ok(None),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(InventoryError::Unreadable),
        Ok(_) => {}
    }
    fs::read_dir(dir)
        .map(Some)
        .map_err(|_| InventoryError::Unreadable)
}

fn charge_entry(remaining: &mut usize) -> Result<(), InventoryError> {
    *remaining = remaining
        .checked_sub(1)
        .ok_or(InventoryError::LimitExceeded)?;
    Ok(())
}

fn bounded_entries(
    dir: &Path,
    remaining: &mut usize,
    mut visit: impl FnMut(fs::DirEntry, &mut usize) -> Result<(), InventoryError>,
) -> Result<(), InventoryError> {
    match fs::symlink_metadata(dir) {
        Ok(metadata) if !metadata.file_type().is_dir() => return Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(InventoryError::Unreadable),
        Ok(_) => {}
    }
    for entry in fs::read_dir(dir).map_err(|_| InventoryError::Unreadable)? {
        charge_entry(remaining)?;
        visit(entry.map_err(|_| InventoryError::Unreadable)?, remaining)?;
    }
    Ok(())
}

fn bounded_markdown_files(
    dir: &Path,
    remaining: &mut usize,
    paths: &mut Vec<PathBuf>,
) -> Result<(), InventoryError> {
    bounded_entries(dir, remaining, |entry, _| {
        if entry
            .file_type()
            .map_err(|_| InventoryError::Unreadable)?
            .is_file()
            && entry
                .path()
                .extension()
                .is_some_and(|extension| extension == "md")
        {
            paths.push(entry.path());
        }
        Ok(())
    })
}

/// Canonical flat epic records plus legacy nested epic records.
/// Unreadable inventory entries are errors, never missing records.
pub(crate) fn epic_record_files(pm_root: &Path) -> std::io::Result<Vec<PathBuf>> {
    let epics = pm_root.join("epics");
    let mut paths = unsorted_markdown_files(&epics)?;
    if let Some(entries) = real_directory_entries(&epics)? {
        for entry in entries {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let path = entry.path();
            let Some(name) = path.file_name() else {
                continue;
            };
            let mut filename = name.to_os_string();
            filename.push(".md");
            let nested = path.join(filename);
            match fs::symlink_metadata(&nested) {
                Ok(metadata) if metadata.file_type().is_file() => paths.push(nested),
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
    }
    crate::ids::sort_id_paths(&mut paths);
    Ok(paths)
}

/// Canonical flat task records plus tasks under legacy nested epics.
pub(crate) fn task_record_files(pm_root: &Path) -> std::io::Result<Vec<PathBuf>> {
    // Each folder's listing is gathered unsorted and the whole list sorted
    // once: the order is the same, without sorting the flat list twice.
    let mut paths = unsorted_markdown_files(&pm_root.join("tasks"))?;
    if let Some(entries) = real_directory_entries(&pm_root.join("epics"))? {
        for entry in entries {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                paths.extend(unsorted_markdown_files(&entry.path().join("tasks"))?);
            }
        }
    }
    crate::ids::sort_id_paths(&mut paths);
    Ok(paths)
}

/// Canonical flat spec records.
pub(crate) fn spec_record_files(pm_root: &Path) -> std::io::Result<Vec<PathBuf>> {
    direct_markdown_files(&pm_root.join("specs"))
}

fn direct_markdown_files(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut paths = unsorted_markdown_files(dir)?;
    crate::ids::sort_id_paths(&mut paths);
    Ok(paths)
}

/// The `.md` files directly in `dir`, in directory order, for a caller that
/// sorts the list it builds.
fn unsorted_markdown_files(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    if let Some(entries) = real_directory_entries(dir)? {
        for entry in entries {
            let entry = entry?;
            if entry.file_type()?.is_file()
                && entry
                    .path()
                    .extension()
                    .is_some_and(|extension| extension == "md")
            {
                paths.push(entry.path());
            }
        }
    }
    Ok(paths)
}

/// The record entries that [`task_record_files`] and [`epic_record_files`]
/// leave out because they are links: a `.md` file in a tasks or epics
/// folder, an epic folder, a nested epic record or a nested tasks folder
/// that is a symbolic link. A caller that must not hide a record names each
/// as unread, so a link never makes a record disappear.
pub(crate) fn linked_record_entries(pm_root: &Path) -> std::io::Result<Vec<PathBuf>> {
    let is_md = |path: &Path| path.extension().is_some_and(|extension| extension == "md");
    let mut linked = Vec::new();
    for kind in ["tasks", "epics"] {
        let Some(entries) = real_directory_entries(&pm_root.join(kind))? else {
            continue;
        };
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            let file_type = entry.file_type()?;
            if file_type.is_symlink() && (is_md(&path) || kind == "epics") {
                linked.push(path);
            } else if file_type.is_dir() && kind == "epics" {
                let Some(name) = path.file_name() else {
                    continue;
                };
                let mut filename = name.to_os_string();
                filename.push(".md");
                for nested in [path.join(filename), path.join("tasks")] {
                    match fs::symlink_metadata(&nested) {
                        Ok(metadata) if metadata.file_type().is_symlink() => linked.push(nested),
                        Ok(_) => {}
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        Err(error) => return Err(error),
                    }
                }
                if let Some(tasks) = real_directory_entries(&path.join("tasks"))? {
                    for task in tasks {
                        let task = task?;
                        if task.file_type()?.is_symlink() && is_md(&task.path()) {
                            linked.push(task.path());
                        }
                    }
                }
            }
        }
    }
    linked.sort();
    Ok(linked)
}

/// Whether `project-management` or one of its kind folders is a symbolic
/// link, junction or other reparse point, by the test the contained walk
/// applies. Summaries use it to name a refused records folder instead of
/// treating an empty or dangling target as absent (issue 94). A folder
/// that cannot be read counts as refused too, so the store names the error
/// instead of the summary reading it as absent (issue 79).
pub(crate) fn records_folder_is_linked(pm_root: &Path) -> bool {
    std::iter::once(pm_root.to_path_buf())
        .chain(["epics", "specs", "tasks"].map(|kind| pm_root.join(kind)))
        .any(|path| crate::contained::is_link_at(&path).unwrap_or(true))
}

fn real_directory_entries(dir: &Path) -> std::io::Result<Option<fs::ReadDir>> {
    match fs::symlink_metadata(dir) {
        Ok(metadata) if metadata.file_type().is_dir() => fs::read_dir(dir).map(Some),
        Ok(_) => Ok(None),
        // Missing only when proven: below a dangling link the home cannot
        // be read.
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound
                && crate::absence::proven_absent(dir)? =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn r16_inventory_does_not_hide_directory_read_errors() {
        let dir = tempfile::tempdir().unwrap();
        let blocked = dir.path().join("blocked");
        std::os::unix::fs::symlink("blocked", &blocked).unwrap();
        assert!(task_record_files(&blocked).is_err());
        assert!(epic_record_files(&blocked).is_err());
        assert!(spec_record_files(&blocked).is_err());
    }

    /// A record home below a dangling link cannot be read; it is never an
    /// empty home. A missing home, or one without the folder, stays empty.
    #[cfg(unix)]
    #[test]
    fn r23_a_dangling_record_home_is_not_empty() {
        let dir = tempfile::tempdir().unwrap();
        let pm = dir.path().join("project-management");
        assert!(task_record_files(&pm).unwrap().is_empty());
        fs::create_dir(&pm).unwrap();
        assert!(task_record_files(&pm).unwrap().is_empty());
        assert!(epic_record_files(&pm).unwrap().is_empty());
        fs::remove_dir(&pm).unwrap();
        std::os::unix::fs::symlink("gone", &pm).unwrap();
        assert!(task_record_files(&pm).is_err());
        assert!(epic_record_files(&pm).is_err());
    }

    /// Record files list by id number, so TSK-1000 follows TSK-999 and
    /// TSK-10000 follows TSK-1000, in every inventory.
    #[test]
    fn record_files_list_by_id_number_past_three_digits() {
        let dir = tempfile::tempdir().unwrap();
        let pm = dir.path();
        fs::create_dir_all(pm.join("tasks")).unwrap();
        fs::create_dir_all(pm.join("specs")).unwrap();
        fs::create_dir_all(pm.join("epics")).unwrap();
        for id in ["10000", "1000", "999", "100"] {
            fs::write(pm.join(format!("tasks/TSK-{id}.md")), "task").unwrap();
            fs::write(pm.join(format!("specs/SPC-{id}.md")), "spec").unwrap();
            fs::write(pm.join(format!("epics/EPC-{id}.md")), "epic").unwrap();
        }
        let names = |paths: Vec<PathBuf>| -> Vec<String> {
            paths
                .iter()
                .map(|path| path.file_stem().unwrap().to_string_lossy().into_owned())
                .collect()
        };
        let expected = |prefix: &str| -> Vec<String> {
            ["100", "999", "1000", "10000"]
                .iter()
                .map(|id| format!("{prefix}-{id}"))
                .collect()
        };
        assert_eq!(names(task_record_files(pm).unwrap()), expected("TSK"));
        assert_eq!(names(spec_record_files(pm).unwrap()), expected("SPC"));
        assert_eq!(names(epic_record_files(pm).unwrap()), expected("EPC"));
        let bounded = bounded_record_files(pm, 100).unwrap();
        assert_eq!(names(bounded.tasks), expected("TSK"));
        assert_eq!(names(bounded.specs), expected("SPC"));
        assert_eq!(names(bounded.epics), expected("EPC"));
    }

    #[test]
    fn task_activation_probe_reads_only_supported_task_homes() {
        let dir = tempfile::tempdir().unwrap();
        let pm = dir.path();
        fs::create_dir_all(pm.join("tasks")).unwrap();
        fs::create_dir_all(pm.join("specs")).unwrap();
        fs::create_dir_all(pm.join("epics/EPC-002/tasks")).unwrap();
        fs::write(pm.join("tasks/notes.md"), "foreign note").unwrap();
        fs::write(pm.join("specs/SPC-001.md"), "unrelated spec").unwrap();
        assert!(!has_task_record_path(pm, 4).unwrap());

        fs::write(pm.join("epics/EPC-002/tasks/TSK-002-001.md"), "not YAML").unwrap();
        assert!(has_task_record_path(pm, 4).unwrap());
        fs::remove_file(pm.join("epics/EPC-002/tasks/TSK-002-001.md")).unwrap();
        fs::write(pm.join("tasks/TSK-001.md"), "not YAML").unwrap();
        // Directory order is platform-defined (NTFS lists notes.md first), so
        // budget both flat entries rather than depend on enumeration order.
        assert!(has_task_record_path(pm, 2).unwrap());
    }

    #[test]
    fn task_activation_probe_reports_bounded_uncertainty() {
        let dir = tempfile::tempdir().unwrap();
        let pm = dir.path();
        fs::create_dir_all(pm.join("tasks")).unwrap();
        fs::write(pm.join("tasks/notes.md"), "foreign note").unwrap();
        assert!(matches!(
            has_task_record_path(pm, 0),
            Err(InventoryError::LimitExceeded)
        ));
        assert!(!has_task_record_path(pm, 1).unwrap());

        // An unrelated spec directory is never part of this decision.
        fs::create_dir_all(pm.join("specs")).unwrap();
        for index in 0..10 {
            fs::write(pm.join(format!("specs/SPC-{index:03}.md")), "spec").unwrap();
        }
        assert!(!has_task_record_path(pm, 1).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn task_activation_probe_does_not_follow_task_symlinks() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let pm = dir.path();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("TSK-001.md"), "external").unwrap();
        fs::create_dir_all(pm.join("epics/EPC-001")).unwrap();
        symlink(outside.path(), pm.join("tasks")).unwrap();
        symlink(outside.path(), pm.join("epics/EPC-001/tasks")).unwrap();
        assert!(!has_task_record_path(pm, 1).unwrap());

        fs::remove_file(pm.join("tasks")).unwrap();
        fs::create_dir_all(pm.join("tasks")).unwrap();
        symlink(
            outside.path().join("TSK-001.md"),
            pm.join("tasks/TSK-001.md"),
        )
        .unwrap();
        assert!(!has_task_record_path(pm, 2).unwrap());

        let linked_parent = tempfile::tempdir().unwrap();
        symlink(pm, linked_parent.path().join("project-management")).unwrap();
        assert!(
            !has_task_record_path(&linked_parent.path().join("project-management"), 2).unwrap()
        );
    }

    #[test]
    fn bounded_inventory_matches_existing_layouts_and_fails_before_truncating() {
        let dir = tempfile::tempdir().unwrap();
        let pm = dir.path();
        fs::create_dir_all(pm.join("tasks")).unwrap();
        fs::create_dir_all(pm.join("specs")).unwrap();
        fs::create_dir_all(pm.join("epics/EPC-002/tasks")).unwrap();
        for path in [
            "tasks/TSK-001.md",
            "specs/SPC-001.md",
            "epics/EPC-001.md",
            "epics/EPC-002/EPC-002.md",
            "epics/EPC-002/tasks/TSK-002-001.md",
        ] {
            fs::write(pm.join(path), "record").unwrap();
        }
        let files = bounded_record_files(pm, 6).unwrap();
        assert_eq!(files.tasks, task_record_files(pm).unwrap());
        assert_eq!(files.epics, epic_record_files(pm).unwrap());
        assert_eq!(files.specs, spec_record_files(pm).unwrap());
        assert!(matches!(
            bounded_record_files(pm, 5),
            Err(InventoryError::LimitExceeded)
        ));
        fs::write(pm.join("tasks/not-a-record.txt"), "ignored but counted").unwrap();
        assert!(matches!(
            bounded_record_files(pm, 6),
            Err(InventoryError::LimitExceeded)
        ));
    }

    #[test]
    fn enumerates_flat_and_legacy_records_without_following_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let pm = dir.path();
        fs::create_dir_all(pm.join("epics/EPC-002/tasks")).unwrap();
        fs::create_dir_all(pm.join("tasks")).unwrap();
        fs::create_dir_all(pm.join("specs")).unwrap();
        fs::write(pm.join("epics/EPC-001.md"), "").unwrap();
        fs::write(pm.join("epics/EPC-002/EPC-002.md"), "").unwrap();
        fs::write(pm.join("tasks/TSK-001-001.md"), "").unwrap();
        fs::write(pm.join("epics/EPC-002/tasks/TSK-002-001.md"), "").unwrap();
        fs::write(pm.join("specs/SPC-001.md"), "").unwrap();

        assert_eq!(epic_record_files(pm).unwrap().len(), 2);
        assert_eq!(task_record_files(pm).unwrap().len(), 2);
        assert_eq!(spec_record_files(pm).unwrap().len(), 1);

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(pm.join("epics/EPC-001.md"), pm.join("epics/EPC-999.md"))
                .unwrap();
            std::os::unix::fs::symlink(pm.join("tasks"), pm.join("epics/EPC-998")).unwrap();
            assert_eq!(epic_record_files(pm).unwrap().len(), 2);
            assert_eq!(task_record_files(pm).unwrap().len(), 2);

            let linked_pm = tempfile::tempdir().unwrap();
            std::os::unix::fs::symlink(pm.join("epics"), linked_pm.path().join("epics")).unwrap();
            assert!(epic_record_files(linked_pm.path()).unwrap().is_empty());
            assert!(task_record_files(linked_pm.path()).unwrap().is_empty());
        }
    }
    #[cfg(unix)]
    #[test]
    fn r16_bounded_inventory_keeps_non_utf8_epic_directories() {
        use std::os::unix::ffi::OsStrExt;
        let dir = tempfile::tempdir().unwrap();
        let nested = dir
            .path()
            .join("epics")
            .join(std::ffi::OsStr::from_bytes(b"odd\xff"));
        std::fs::create_dir(dir.path().join("epics")).unwrap();
        match std::fs::create_dir(&nested) {
            Ok(()) => {}
            Err(error)
                if cfg!(target_os = "macos")
                    && (error.raw_os_error() == Some(92)
                        || error.kind() == std::io::ErrorKind::PermissionDenied) =>
            {
                // This macOS filesystem rejects the invalid-byte name before
                // inventory can run. Linux exercises the byte-path fixture.
                eprintln!("non-UTF-8 directory fixture unavailable on this filesystem: {error}");
                return;
            }
            Err(error) => panic!("cannot create non-UTF-8 directory fixture: {error}"),
        }
        let task = nested.join("tasks/TSK-001.md");
        std::fs::create_dir(nested.join("tasks")).unwrap();
        std::fs::write(&task, "task").unwrap();
        let inventory = bounded_record_files(dir.path(), 10).unwrap();
        assert_eq!(inventory.tasks, [task]);
    }
}
